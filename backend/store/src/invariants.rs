//! Exercise writes, not just statement preparation.
use super::*;
use view::View;

fn repository(v: &mut View, format: &str) -> String {
    v.run("INSERT INTO repositories (name,key,repo_type,format,storage_path,visibility) VALUES ('Packages','pkg','local',$1,'/data','private') RETURNING id", vec![format.encode()]).unwrap().rows[0].get(0)
}

fn package(v: &mut View, repo: &str, path: &str) -> Result<String> {
    let digest = "a".repeat(64);
    Ok(v.run("INSERT INTO artifacts (repository_id,path,name,size_bytes,checksum_sha256,storage_key,content_type) VALUES($1,$2,'test',100,$3,$4,'application/octet-stream') RETURNING id", vec![repo.encode(),path.encode(),digest.clone().encode(),format!("aa/aa/{digest}").encode()])?.rows[0].get(0))
}

#[tokio::test]
#[ignore = "requires a running IndentiaDB tenant"]
async fn durable_registry_whole_table_delete_survives_reopen() {
    let url = std::env::var("INDENTIADB_URL").unwrap();
    let opts = PoolOptions::new().isolated(&uuid::Uuid::new_v4().to_string());
    let writer = opts.clone().connect(&url).await.unwrap();
    query("INSERT INTO advisory_deltas (ecosystem, name) VALUES ('npm','one'),('npm','two')")
        .execute(&writer)
        .await
        .unwrap();
    let replica = opts.clone().connect(&url).await.unwrap();
    let count = || query_scalar::<Graph, i64>("SELECT count(*) FROM advisory_deltas");
    assert_eq!(count().fetch_one(&replica).await.unwrap(), 2);

    let mut tx = writer.begin().await.unwrap();
    query("DELETE FROM advisory_deltas")
        .execute(&mut *tx)
        .await
        .unwrap();
    tx.rollback().await.unwrap();
    assert_eq!(count().fetch_one(&writer).await.unwrap(), 2);

    let removed = query("DELETE FROM advisory_deltas")
        .execute(&writer)
        .await
        .unwrap();
    assert_eq!(removed.rows_affected(), 2);
    assert_eq!(count().fetch_one(&writer).await.unwrap(), 0);
    drop(writer);
    assert_eq!(count().fetch_one(&replica).await.unwrap(), 0);
    let fresh = opts.connect(&url).await.unwrap();
    assert_eq!(count().fetch_one(&fresh).await.unwrap(), 0);
}

#[test]
fn repository_cleanup_journals_and_returns_the_deleted_batch_atomically() {
    let mut view = View::new().unwrap();
    let repo = repository(&mut view, "generic");
    package(&mut view, &repo, "one.bin").unwrap();
    package(&mut view, &repo, "two.bin").unwrap();
    // The first write has no RETURNING clause. The second returns the
    // sizes used by the progress counter. Only the journal uses $2.
    let sql = "WITH batch AS (
                   SELECT id, storage_key FROM artifacts
                   WHERE repository_id = $1 ORDER BY path LIMIT 1
               ), journal AS (
                   INSERT INTO oci_gc_candidates (storage_key, storage_backend)
                   SELECT storage_key, $2 FROM batch
               ), gone AS (
                   DELETE FROM artifacts WHERE id IN (SELECT id FROM batch)
                   RETURNING size_bytes
               )
               SELECT COUNT(*), SUM(size_bytes) FROM gone";
    let totals = "SELECT (SELECT COUNT(*) FROM artifacts),
                         (SELECT COUNT(*) FROM oci_gc_candidates)";
    let counts = |v: &mut View| {
        let response = v.run(totals, vec![]).unwrap();
        (
            response.rows[0].get::<i64, _>(0),
            response.rows[0].get::<i64, _>(1),
        )
    };
    assert_eq!(counts(&mut view), (2, 0));
    view.db.begin();
    let result = view
        .run(sql, vec![repo.encode(), "filesystem".encode()])
        .unwrap();
    assert_eq!(result.rows[0].get::<i64, _>(0), 1);
    assert_eq!(result.rows[0].get::<i64, _>(1), 100);
    assert_eq!(counts(&mut view), (1, 1));
    view.abort();
    assert_eq!(counts(&mut view), (2, 0));
    assert!(view.run("SELECT $1", vec![1.encode(), 2.encode()]).is_err());
}

#[test]
fn repository_visibility_is_normalized_before_notification() {
    let mut v = View::new().unwrap();
    repository(&mut v, "generic");
    v.invalidations.lock().unwrap().clear();
    v.run("UPDATE repositories SET updated_at=NOW()", vec![])
        .unwrap();
    assert!(v.invalidations.lock().unwrap().is_empty());
    for (change, visibility) in [
        ("is_public=true", "public"),
        ("is_public=false", "private"),
        ("visibility='internal'", "internal"),
        ("visibility='public'", "public"),
    ] {
        v.run(&format!("UPDATE repositories SET {change}"), vec![])
            .unwrap();
        v.db.verify_visibility().unwrap();
        let row = v
            .run("SELECT visibility FROM repositories", vec![])
            .unwrap();
        assert_eq!(row.rows[0].get::<String, _>(0), visibility);
        let mut events = v.invalidations.lock().unwrap();
        assert_eq!(events.len(), 1);
        assert!(events[0].1.contains("repository_changed"));
        events.clear();
    }
}

#[test]
fn version_metadata_preserves_boolean_and_structured_values() {
    let mut v = View::new().unwrap();
    for flag in [true, false] {
        let result = v
            .run(
                "SELECT jsonb_set(metadata, '{registry,isLatest}', to_jsonb($2::boolean)),
                    jsonb_set(metadata, '{registry}', $3),
                    jsonb_set(metadata, '{packages}', '[]')
               FROM (SELECT $1 AS metadata)",
                vec![
                    serde_json::json!({"registry":{}}).encode(),
                    flag.encode(),
                    serde_json::json!({"status":"active"}).encode(),
                ],
            )
            .unwrap();
        let row = &result.rows[0];
        assert_eq!(
            row.get::<serde_json::Value, _>(0)["registry"]["isLatest"],
            flag
        );
        assert_eq!(
            row.get::<serde_json::Value, _>(1)["registry"]["status"],
            "active"
        );
        assert_eq!(
            row.get::<serde_json::Value, _>(2)["packages"],
            serde_json::json!([])
        );
    }
}

#[test]
fn retry_deadline_and_scan_reuse_are_time_comparisons() {
    let mut v = View::new().unwrap();
    let sql = "SELECT unixepoch(NOW() + ($1 || ' seconds')::interval) - unixepoch('now'),
                      unixepoch('now') - unixepoch(NOW() - (CASE WHEN findings_count = 0
                        THEN $2 ELSE $3 END || ' days')::interval)
                 FROM (SELECT 0 AS findings_count UNION ALL SELECT 1)";
    let response = v
        .run(sql, vec![30.encode(), "1".encode(), "7".encode()])
        .unwrap();
    for (row, days) in response.rows.iter().zip([1, 7]) {
        assert_eq!(row.get::<i64, _>(0), 30);
        assert_eq!(row.get::<i64, _>(1), days * 86_400);
    }
    assert_eq!(response.rows.len(), 2);
}

#[test]
fn maven_cleanup_protects_companions_sidecars_and_literal_backslashes() {
    let mut v = View::new().unwrap();
    for spelling in ["storageKey", "storage_key"] {
        let data = serde_json::json!({"files": [{(spelling): "g/lib.jar", "size": 20}]});
        let result = v.run(
            r"SELECT metadata->'files' @> jsonb_build_array(jsonb_build_object('storageKey', storage_key))
                     OR metadata->'files' @> jsonb_build_array(jsonb_build_object('storage_key', storage_key)),
                     metadata->'files' @> jsonb_build_array(jsonb_build_object('storageKey', regexp_replace(sidecar, '\.(md5|sha1)$', '')))
                     OR metadata->'files' @> jsonb_build_array(jsonb_build_object('storage_key', regexp_replace(sidecar, '\.(md5|sha1)$', ''))),
                     metadata->'files' @> jsonb_build_array(jsonb_build_object('storageKey', 'unrelated.jar')),
                     'a\b/lib' LIKE 'a\b/' || '%' ESCAPE '',
                     'ab/lib' LIKE 'a\b/' || '%' ESCAPE '',
                     'a_b' LIKE 'a\_b' ESCAPE '\',
                     'axb' LIKE 'a\_b' ESCAPE '\'
                FROM (SELECT $1 AS metadata, 'g/lib.jar' AS storage_key, 'g/lib.jar.sha1' AS sidecar)",
            vec![data.to_string().encode()],
        ).unwrap();
        for (i, expected) in [true, true, false, true, false, true, false]
            .into_iter()
            .enumerate()
        {
            assert_eq!(
                result.rows[0].get::<bool, _>(i),
                expected,
                "{spelling} check {i}"
            );
        }
    }
}

#[test]
fn nested_metadata_types_keys_and_storage_keys() {
    let mut v = View::new().unwrap();
    let result = v
        .run(
            "SELECT jsonb_typeof(metadata -> 'name') = 'string',
                jsonb_typeof(metadata -> 'repodata') = 'object',
                jsonb_typeof(metadata -> 'nothing') = 'null',
                jsonb_typeof(metadata -> 'absent') IS NULL,
                (metadata -> 'repodata') ? 'retry_after',
                NOT ((metadata -> 'repodata') ? 'unparseable'),
                SUBSTRING($2 FROM LENGTH('oci-manifests/') + 1) = 'sha256:abc'
         FROM (SELECT $1 AS metadata)",
            vec![
                r#"{"name":"pkg","nothing":null,"repodata":{"retry_after":42}}"#.encode(),
                "oci-manifests/sha256:abc".encode(),
            ],
        )
        .unwrap();
    for column in 0..7 {
        assert!(
            result.rows[0].get::<bool, _>(column),
            "metadata check {column}"
        );
    }
}

#[test]
fn permissions_are_limited_to_the_allowed_networks() {
    let mut v = View::new().unwrap();
    let sql = "SELECT NOT (p.conditions ? 'allowed_cidrs') OR EXISTS (
        SELECT 1 FROM json_each(p.conditions->'allowed_cidrs') AS ak_ip_cidr
        WHERE registry_cidr_contains(ak_ip_cidr.value, $2::text))
        FROM (SELECT $1 AS conditions) p";
    for (conditions, address, admitted) in [
        ("{}", None, true),
        (r#"{"allowed_cidrs":[]}"#, Some("10.0.0.1"), false),
        (
            r#"{"allowed_cidrs":["10.0.0.0/8"]}"#,
            Some("10.1.1.1"),
            true,
        ),
        (r#"{"allowed_cidrs":["10.0.0.0/8"]}"#, None, false),
        (
            r#"{"allowed_cidrs":["10.0.0.0/8"]}"#,
            Some("11.0.0.1"),
            false,
        ),
        (r#"{"allowed_cidrs":["::1/128"]}"#, Some("::1"), true),
        (r#"{"allowed_cidrs":["invalid"]}"#, Some("127.0.0.1"), false),
    ] {
        let r = v
            .run(sql, vec![conditions.encode(), address.encode()])
            .unwrap();
        assert_eq!(
            r.rows[0].get::<bool, _>(0),
            admitted,
            "{conditions} {address:?}"
        );
    }
}

#[test]
fn rpm_dirty_roots_and_layout_guards() {
    let mut v = View::new().unwrap();
    let repo = repository(&mut v, "rpm");
    let set =
        "INSERT INTO repository_config (repository_id,key,value) VALUES ($1,'repodata_depth',$2)";
    assert!(v.run(set, vec![repo.encode(), "1024".encode()]).is_err());
    v.run(set, vec![repo.encode(), "1".encode()]).unwrap();
    for path in [
        "test.rpm",
        "a/../test.rpm",
        "repodata/test.rpm",
        "a%2fb/test.rpm",
    ] {
        assert!(package(&mut v, &repo, path).is_err(), "{path}");
    }
    package(&mut v, &repo, "linux/test.rpm").unwrap();
    package(&mut v, &repo, "linux/package.rpm").unwrap();
    let dirty = v
        .run("SELECT root FROM rpm_repodata_dirty", vec![])
        .unwrap();
    assert_eq!(dirty.rows.len(), 1);
    assert_eq!(dirty.rows[0].get::<String, _>(0), "linux");
    assert!(
        v.run(
            "UPDATE repository_config SET value='0' WHERE repository_id=$1",
            vec![repo.encode()]
        )
        .is_err()
    );
    assert!(
        v.run(
            "DELETE FROM repository_config WHERE repository_id=$1",
            vec![repo.encode()]
        )
        .is_err()
    );
    let source = include_str!("../../src/services/rpm_repodata_builder.rs");
    let moved = source
        .split_once("const MOVED_SQL: &str = \"")
        .unwrap()
        .1
        .split_once("\";")
        .unwrap()
        .0
        .replace("\\\n", " ");
    v.run(
        &format!("UPDATE rpm_repodata_roots AS rr SET dirty_since=clock_time() WHERE {moved}"),
        vec![],
    )
    .unwrap();
}

#[test]
fn origin_is_normalized_and_immutable_and_usage_tracks_deletion() {
    let mut v = View::new().unwrap();
    let repo = repository(&mut v, "generic");
    v.run("UPDATE repositories SET repo_type='remote',upstream_url='HTTPS://u:p@EXAMPLE.INVALID/Path/' WHERE id=$1",vec![repo.encode()]).unwrap();
    let id = package(&mut v, &repo, "a/test").unwrap();
    let r = v
        .run(
            "SELECT origin FROM artifacts WHERE id=$1",
            vec![id.encode()],
        )
        .unwrap();
    let origin: serde_json::Value = r.rows[0].get(0);
    assert_eq!(origin["kind"], "proxy");
    assert_eq!(origin["upstream_url"], "https://example.invalid/Path");
    assert!(
        v.run(
            "UPDATE artifacts SET origin='{}' WHERE id=$1",
            vec![id.encode()]
        )
        .is_err()
    );
    // A hosted origin may be relabelled migration by a source-metadata
    // backfill (same repository); the reverse stays immutable.
    let hosted_repo: String = v
        .run(
            "INSERT INTO repositories (name,key,repo_type,format,storage_path,visibility) \
             VALUES ('Hosted','pkg-hosted','local','generic','/data','private') RETURNING id",
            vec![],
        )
        .unwrap()
        .rows[0]
        .get(0);
    let hosted_id = package(&mut v, &hosted_repo, "b/test").unwrap();
    let hosted_origin: serde_json::Value = v
        .run(
            "SELECT origin FROM artifacts WHERE id=$1",
            vec![hosted_id.encode()],
        )
        .unwrap()
        .rows[0]
        .get(0);
    let hosted_text = hosted_origin.to_string();
    let migration_text = hosted_text.replace("\"hosted\"", "\"migration\"");
    v.run(
        "UPDATE artifacts SET origin=$2 WHERE id=$1",
        vec![hosted_id.encode(), migration_text.encode()],
    )
    .unwrap();
    assert!(
        v.run(
            "UPDATE artifacts SET origin=$2 WHERE id=$1",
            vec![hosted_id.encode(), hosted_text.encode()],
        )
        .is_err()
    );
    let usage = "SELECT hosted_bytes FROM repository_usage_ledger WHERE repository_id=$1";
    assert_eq!(
        v.run(usage, vec![repo.encode()]).unwrap().rows[0].get::<i64, _>(0),
        100
    );
    v.run(
        "UPDATE artifacts SET is_deleted=true WHERE id=$1",
        vec![id.encode()],
    )
    .unwrap();
    assert_eq!(
        v.run(usage, vec![repo.encode()]).unwrap().rows[0].get::<i64, _>(0),
        0
    );
    assert!(
        v.run(
            "SELECT deleted_at IS NOT NULL FROM artifacts WHERE id=$1",
            vec![id.encode()]
        )
        .unwrap()
        .rows[0]
            .get::<bool, _>(0)
    );
}

#[test]
fn bulk_conda_marks_once_per_key_per_statement() {
    let mut v = View::new().unwrap();
    let repo = repository(&mut v, "conda");
    for path in ["noarch/a.conda", "noarch/b.conda", "linux-64/a.conda"] {
        package(&mut v, &repo, path).unwrap();
    }
    v.run("DELETE FROM conda_shard_dirty", vec![]).unwrap();
    for (status, expected) in [("rejected", 2), ("quarantined", 4)] {
        v.run(
            "UPDATE artifacts SET quarantine_status=$1",
            vec![status.encode()],
        )
        .unwrap();
        let marks = v
            .run("SELECT count(*) FROM conda_shard_dirty", vec![])
            .unwrap();
        assert_eq!(marks.rows[0].get::<i64, _>(0), expected);
    }
}

#[test]
fn conda_shard_marks_follow_metadata_and_removal() {
    let mut v = View::new().unwrap();
    let repo = repository(&mut v, "conda");
    let id = package(&mut v, &repo, "linux-64/test.conda").unwrap();
    v.run(r#"INSERT INTO artifact_metadata (artifact_id,format,metadata) VALUES($1,'conda','{"name":"new","subdir":"noarch"}')"#,vec![id.encode()]).unwrap();
    let sql = "SELECT count(*) FROM conda_shard_dirty WHERE package_name='new' AND subdir='noarch'";
    let before: i64 = v.run(sql, vec![]).unwrap().rows[0].get(0);
    assert!(before > 0);
    v.run("DELETE FROM artifacts WHERE id=$1", vec![id.encode()])
        .unwrap();
    assert!(v.run(sql, vec![]).unwrap().rows[0].get::<i64, _>(0) > before);
}

/// Produce an archive entirely in memory. All source rows here are fixtures.
/// The export format deliberately contains no executable statements.
fn snapshot(v: &mut View) -> (String, usize) {
    use serde_json::{Value, json};
    use std::fmt::Write;
    let mut output = String::from("{\"arsenal\":1}\n");
    let mut total = 0;
    for table in archive::tables().filter(|t| *t != "migration_sync_history") {
        let sql = format!(
            "SELECT {} FROM \"{table}\" t",
            archive::project(table).unwrap()
        );
        let rows = v.run(&sql, vec![]).unwrap().rows;
        for row in &rows {
            let mut fields = row.get::<Value, _>(0);
            if matches!(table, "users" | "groups") {
                fields.as_object_mut().unwrap().remove("migration_metadata");
            }
            writeln!(output, "{}", json!({"table":table,"row":fields})).unwrap();
        }
        total += rows.len();
        writeln!(output, "{}", json!({"table":table,"count":rows.len()})).unwrap();
    }
    output.push_str("{\"end\":true}\n");
    (output, total)
}

/// Exercise the release importer and the HTTP API without a legacy server.
/// The fixture uses the complete source layout, including zero-count tables.
#[test]
#[ignore = "requires arsenal, arsenal-import and the IndentiaDB executable"]
fn full_import_e2e() {
    use std::io::Write;
    use std::process::{Command, Stdio};
    let mut source = View::new().unwrap();
    let secret = format!("Fixture7!{}", uuid::Uuid::new_v4());
    let hash = bcrypt::hash(&secret, 4).unwrap();
    source.run(
        "INSERT INTO users (username,email,password_hash) VALUES ('migrated','migrated@example.invalid',$1)",
        vec![hash.encode()],
    ).unwrap();
    let repo: String = source
        .run(
            "INSERT INTO repositories (name,key,repo_type,format,storage_path,visibility)
         VALUES ('Carried over','oldpkg','local','generic','oldpkg','private') RETURNING id",
            vec![],
        )
        .unwrap()
        .rows[0]
        .get(0);
    source.run(
        "INSERT INTO permissions(principal_type,principal_id,target_type,target_id,actions,conditions)
         SELECT 'user',id,'repository',$1,$2,$3 FROM users WHERE username='migrated'",
        vec![repo.encode(), serde_json::json!(["read"]).encode(),
             serde_json::json!({"allowed_cidrs":["127.0.0.0/8"]}).encode()],
    ).unwrap();
    let blob = b"existing artifact";
    source.run(
        "INSERT INTO artifacts (repository_id,path,name,size_bytes,checksum_sha256,storage_key,content_type)
         VALUES ($1,'example/former-library.jar','former-library.jar',$2,$3,'existing/object','application/octet-stream')",
        vec![repo.encode(), (blob.len() as i64).encode(), graph::hash(blob).encode()],
    ).unwrap();
    source.run(
        "INSERT INTO scan_queue (kind,repository_id,cache_path,digest) VALUES ('proxy_file',$1,'existing/object',$2)",
        vec![repo.encode(), graph::hash(blob).encode()],
    ).unwrap();
    let (data, _) = snapshot(&mut source);
    for mode in ["--import", "--import-index"] {
        let mut child = Command::new("node")
            .current_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."))
            .args(["scripts/indentiadb/registry-e2e.mjs", mode])
            .env("ARSENAL_TEST_FIXTURE_PASSWORD", &secret)
            .stdin(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(data.as_bytes())
            .unwrap();
        assert!(child.wait().unwrap().success(), "failed {mode}");
    }
}

#[tokio::test]
#[ignore = "requires a running IndentiaDB tenant"]
async fn durable_registry_import_preserves_accounts_permissions_and_pending_jobs() {
    use crate::graph::Remote;
    let url = std::env::var("INDENTIADB_URL").unwrap();
    let tenant = std::env::var("ARSENAL_TENANT").unwrap();
    let scope = uuid::Uuid::new_v4().to_string();
    let remote = Remote::new(&url, &tenant, Some(&scope)).unwrap();
    let mut source = View::new().unwrap();
    let repo = repository(&mut source, "generic");
    let artifact = package(&mut source, &repo, "lib/example.jar").unwrap();
    source
        .run(
            "INSERT INTO users (username,email) VALUES ('old-reader','old-reader@example.invalid')",
            vec![],
        )
        .unwrap();
    source
        .run("INSERT INTO groups (name) VALUES ('readers')", vec![])
        .unwrap();
    source.run("INSERT INTO user_group_members(user_id,group_id) SELECT u.id,g.id FROM users u,groups g WHERE u.username='old-reader' AND g.name='readers'",vec![]).unwrap();
    source.run("INSERT INTO permissions(principal_type,principal_id,target_type,target_id,actions) SELECT 'group',id,'repository',$1,$2 FROM groups WHERE name='readers'",vec![repo.encode(),serde_json::json!(["read"]).encode()]).unwrap();
    source.run("INSERT INTO scan_queue (kind,repository_id,cache_path,digest) VALUES ('proxy_file',$1,'old-cache-key','old-digest')",vec![repo.encode()]).unwrap();
    let (data, n) = snapshot(&mut source);
    for corrupt in [
        data.lines().take(6).collect::<Vec<_>>().join("\n"),
        data.replace("\"size_bytes\":100", "\"size_bytes\":\"100\""),
        data.replace("\"visibility\":\"private\"", "\"visibility\":\"public\""),
        data.replace("\"actions\":[\"read\"]", "\"actions\":[7]"),
        data.replace(
            "\"username\":\"old-reader\"",
            "\"unexpected\":\"old-reader\"",
        ),
        data.replacen(&repo, &uuid::Uuid::new_v4().to_string(), 1),
    ] {
        assert_ne!(corrupt, data);
        assert!(view::restore(&remote, corrupt.as_bytes()).await.is_err());
        assert_eq!(remote.head().await.unwrap(), "");
    }
    assert_eq!(view::restore(&remote, data.as_bytes()).await.unwrap(), n);
    let before = remote.head().await.unwrap();
    assert!(view::restore(&remote, data.as_bytes()).await.is_err());
    assert_eq!(remote.head().await.unwrap(), before);
    let db = PoolOptions::new()
        .isolated(&scope)
        .connect(&url)
        .await
        .unwrap();
    let actual: (String, String, serde_json::Value) = query_as(
        "SELECT a.id,q.cache_path,p.actions FROM users u
          JOIN user_group_members gm ON gm.user_id=u.id
          JOIN permissions p ON p.principal_id=gm.group_id AND p.principal_type='group'
          JOIN artifacts a ON a.repository_id=p.target_id
          JOIN scan_queue q ON q.repository_id=a.repository_id
         WHERE u.username='old-reader' AND a.path='lib/example.jar'",
    )
    .fetch_one(&db)
    .await
    .unwrap();
    assert_eq!(
        actual,
        (
            artifact,
            "old-cache-key".into(),
            serde_json::json!(["read"])
        )
    );
    // Both clients start at the same imported head. A losing writer has to
    // refresh the view before selecting work again.
    let reopen = || PoolOptions::new().isolated(&scope);
    let other = reopen().connect(&url).await.unwrap();
    let (a, b) = tokio::join!(
        contract::claim("worker-a").fetch_all(&db),
        contract::claim("worker-b").fetch_all(&other)
    );
    let claims = [a.unwrap(), b.unwrap()].concat();
    assert_eq!(claims.len(), 1);
    let claim = &claims[0];
    assert_eq!(claim.get::<String, _>("cache_path"), "old-cache-key");
    let id = claim.get::<uuid::Uuid, _>("id");
    let token = claim.get::<uuid::Uuid, _>("claim_token");
    drop((db, other));
    let restarted = reopen().connect(&url).await.unwrap();
    assert!(
        contract::claim("late")
            .fetch_all(&restarted)
            .await
            .unwrap()
            .is_empty()
    );
    let finish = |claim_token: uuid::Uuid| {
        query("DELETE FROM scan_queue WHERE id = $1 AND state = 'running' AND claim_token = $2 AND NOT requeue")
            .bind(id).bind(claim_token)
    };
    for (candidate, expected) in [(uuid::Uuid::new_v4(), 0), (token, 1), (token, 0)] {
        assert_eq!(
            finish(candidate)
                .execute(&restarted)
                .await
                .unwrap()
                .rows_affected(),
            expected
        );
    }
}

#[test]
fn lifecycle_selectors_and_exclusions_protect_the_same_versions() {
    let mut v = View::new().unwrap();
    let sql = "SELECT a.name !~ $1 AND ($2::TEXT IS NULL OR COALESCE(a.version,'') ~ $2::TEXT)
       AND NOT (coalesce(a.version,'') ~ ANY($3::TEXT[]))
       FROM (SELECT 'pkg' AS name, $4 AS version) a";
    for (version, expected) in [
        ("v1-stable", false),
        ("v1-rc", false),
        ("v1-stabled", true),
        ("other", false),
    ] {
        let r = v
            .run(
                sql,
                vec![
                    "^internal".encode(),
                    "^v1".encode(),
                    serde_json::json!([r"\ystable\y", r"\mrc\M"]).encode(),
                    version.encode(),
                ],
            )
            .unwrap();
        assert_eq!(r.rows[0].get::<bool, _>(0), expected, "{version}");
    }
    assert!(registry_pattern(r"\\y").unwrap().is_match(r"\y"));
    for rejected in [
        r"^v\d+\z",
        r"\pL",
        r"(?P<n>sha)",
        r"^sha-(?i)abc",
        "[unclosed",
        "(((",
    ] {
        assert!(registry_pattern(rejected).is_err());
    }
}

#[test]
fn task_windows_and_tuple_filters_preserve_the_filtered_count() {
    let mut v = View::new().unwrap();
    let result=v.run("WITH sample(k,v) AS (VALUES ('a',1),('a',2),('b',3)) SELECT s.*,COUNT(*) OVER () AS total FROM sample s WHERE (s.k,s.v) IN (SELECT k,v FROM sample WHERE v>1) ORDER BY s.v DESC LIMIT 1",vec![]).unwrap();
    assert_eq!(result.rows.len(), 1);
    let r = &result.rows[0];
    assert_eq!(r.get::<String, _>("k"), "b");
    assert_eq!(r.get::<i64, _>("v"), 3);
    assert_eq!(r.get::<i64, _>("total"), 2);
}

#[test]
fn ranking_and_aggregate_windows_follow_sql_frames() {
    let mut v = View::new().unwrap();
    let rows = v.run("WITH sample(g,ver,at,size) AS (VALUES ('a','1',1,10),('a','1',3,20),('a','2',2,30),('a','3',2,40),('b','9',5,50)) SELECT g,ver,at,max(at) OVER (PARTITION BY g,ver) AS ver_at,rank() OVER (PARTITION BY g ORDER BY at DESC) AS rk,dense_rank() OVER (PARTITION BY g ORDER BY at DESC) AS drk,sum(size) OVER (PARTITION BY g ORDER BY at) AS running FROM sample ORDER BY g,at,ver", vec![]).unwrap().rows;
    let got = rows
        .iter()
        .map(|r| {
            (
                r.get::<String, _>("ver"),
                r.get::<i64, _>("ver_at"),
                r.get::<i64, _>("rk"),
                r.get::<i64, _>("drk"),
                r.get::<i64, _>("running"),
            )
        })
        .collect::<Vec<_>>();
    let row = |ver: &str, at, rk, drk, run| (ver.to_owned(), at, rk, drk, run);
    assert_eq!(
        got,
        [
            row("1", 3, 4, 3, 10),
            row("2", 2, 2, 2, 80),
            row("3", 2, 2, 2, 80),
            row("1", 3, 1, 1, 100),
            row("9", 5, 1, 1, 50),
        ]
    );
    // The lifecycle preview shape: aggregates over a windowed derived table.
    let total = v.run("WITH sample(g,ver,at,size) AS (VALUES ('a','1',1,10),('a','1',3,20),('a','2',2,30),('a','3',2,40)), ranked AS (SELECT size, dense_rank() OVER (PARTITION BY g ORDER BY ver_at DESC, ver DESC) AS rn FROM (SELECT sample.*, max(at) OVER (PARTITION BY g, ver) AS ver_at FROM sample) s) SELECT COUNT(*) AS count, COALESCE(SUM(size), 0) AS bytes FROM ranked WHERE rn > 1", vec![]).unwrap().rows;
    assert_eq!(total[0].get::<i64, _>("count"), 2);
    assert_eq!(total[0].get::<i64, _>("bytes"), 70);
}

#[test]
fn recursive_path_expansion_evaluates_non_recursive_union_once() {
    let mut view = View::new().unwrap();
    let rows=view.run("WITH RECURSIVE roots AS (SELECT 1 AS depth UNION ALL SELECT 2), paths(n) AS (SELECT depth FROM roots UNION ALL SELECT n+1 FROM paths WHERE n<3) SELECT n, count(*) AS hits FROM paths GROUP BY n ORDER BY n",vec![]).unwrap().rows;
    assert_eq!(
        rows.iter()
            .map(|r| r.get::<i64, _>("hits"))
            .collect::<Vec<_>>(),
        [1, 2, 2]
    );
}

#[test]
fn failed_batch_and_nested_rollback_leave_no_rows_or_side_effects() {
    let mut view = View::new().unwrap();
    view.db.begin();
    view.run("INSERT INTO groups(name) VALUES ('keep')", vec![])
        .unwrap();
    let failure = view
        .run("INSERT INTO groups(name) VALUES ('other'),('keep')", vec![])
        .err()
        .unwrap();
    assert!(failure.as_database_error().unwrap().is_unique_violation());
    view.db.begin();
    view.run("DELETE FROM groups", vec![]).unwrap();
    view.db.rollback();
    let rows = view.run("SELECT g.* FROM groups g", vec![]).unwrap().rows;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].get::<String, _>("name"), "keep");
    view.abort();
    assert!(view.invalidations.lock().unwrap().is_empty());
    assert!(
        view.run("SELECT * FROM groups", vec![])
            .unwrap()
            .rows
            .is_empty()
    );
}

#[test]
fn read_only_projection_rejects_writes_in_a_cte() {
    let mut v = View::new().unwrap();
    v.db.readonly = true;
    let err = v
        .run(
            "WITH changed AS (DELETE FROM users RETURNING id) SELECT * FROM changed",
            vec![],
        )
        .err()
        .unwrap();
    assert_eq!(err.as_database_error().unwrap().state, "25006");
}

/// Synthetic snapshot produced with source constraints and triggers enabled.
/// It has one row per table and a second peer for the peer connection.
/// No live accounts, tokens or customer records are used.
#[tokio::test]
#[ignore = "requires a running IndentiaDB tenant"]
async fn durable_registry_every_source_field_survives_reopen() {
    use crate::graph::Remote;
    use serde_json::Value;
    use std::collections::BTreeMap;
    let input = include_str!("../tests/fixtures/registry-v1.ndjson");
    let url = std::env::var("INDENTIADB_URL").unwrap();
    let tenant = std::env::var("ARSENAL_TENANT").unwrap();
    let scope = uuid::Uuid::new_v4().to_string();
    let remote = Remote::new(&url, &tenant, Some(&scope)).unwrap();
    let mut expected = BTreeMap::<String, Vec<Value>>::new();
    let mut cells = 0;
    for line in input.lines() {
        let mut item: Value = serde_json::from_str(line).unwrap();
        let table = item["table"].as_str().unwrap_or_default().to_owned();
        let Some(row) = item.get_mut("row") else {
            continue;
        };
        let schema = &archive::SCHEMA[&table];
        for (k, v) in row.as_object_mut().unwrap() {
            cells += 1;
            if schema[k] == "timestamptz" && !v.is_null() {
                let ts = v
                    .as_str()
                    .unwrap()
                    .parse::<chrono::DateTime<chrono::Utc>>()
                    .unwrap();
                *v = Value::String(ts.to_rfc3339_opts(chrono::SecondsFormat::Micros, true));
            }
        }
        expected.entry(table).or_default().push(row.take());
    }
    assert_eq!((expected.len(), cells), (316, 2892));
    assert_eq!(view::restore(&remote, input.as_bytes()).await.unwrap(), 317);
    drop(remote);
    let pool = PoolOptions::new()
        .isolated(&scope)
        .connect(&url)
        .await
        .unwrap();
    let mut tx = pool.begin().await.unwrap();
    for table in archive::tables() {
        let rows: Vec<Value> = query_scalar(format!("SELECT row_to_json(t) FROM {table} t"))
            .fetch_all(&mut *tx)
            .await
            .unwrap();
        let mut wanted = expected.remove(table).unwrap_or_default();
        assert_eq!(rows.len(), wanted.len(), "row count in {table}");
        for actual in rows {
            let i = wanted
                .iter()
                .position(|row| {
                    row.as_object()
                        .unwrap()
                        .iter()
                        .all(|(k, v)| actual.get(k) == Some(v))
                })
                .unwrap_or_else(|| panic!("different values in {table}"));
            wanted.swap_remove(i);
        }
    }
    assert!(expected.is_empty());
    tx.commit().await.unwrap();
}

#[test]
fn replacing_and_removing_a_tag_does_not_corrupt_other_metadata() {
    let mut view = View::new().unwrap();
    let repo = repository(&mut view, "npm");
    let upsert = "INSERT INTO npm_dist_tags(repository_id,name,tags) VALUES ($1,'demo',$2) ON CONFLICT(repository_id,name) DO UPDATE SET tags=npm_dist_tags.tags || EXCLUDED.tags";
    for tags in [
        serde_json::json!({"next":"1.0","latest":"0.9","other":null}),
        serde_json::json!({"latest":"1.1"}),
    ] {
        view.run(upsert, vec![repo.encode(), tags.encode()])
            .unwrap();
    }
    view.run(
        "UPDATE npm_dist_tags SET tags=tags - $1 WHERE repository_id=$2 AND tags ? $1",
        vec!["next".encode(), repo.encode()],
    )
    .unwrap();
    let row = &view
        .run(
            "SELECT tags,'{}' || '{}' AS literal FROM npm_dist_tags",
            vec![],
        )
        .unwrap()
        .rows[0];
    assert_eq!(
        row.get::<serde_json::Value, _>("tags"),
        serde_json::json!({"latest":"1.1","other":null})
    );
    assert_eq!(row.get::<String, _>("literal"), "{}{}");
}

#[test]
fn compound_comparisons_and_json_selectors_preserve_predicates() {
    let mut view = View::new().unwrap();
    let row=&view.run("SELECT (1,2)<(1,3), (2,NULL)<(3,0), (1,NULL)=(1,3), FALSE OR 'x' IS DISTINCT FROM 'x' OR 'y' IS DISTINCT FROM 'y' OR FALSE,
 '{\"rule_id\":\"expected\"}'->>'rule_id' = $1",vec!["expected".encode()]).unwrap().rows[0];
    assert!(row.get::<bool, _>(0));
    assert!(row.get::<bool, _>(1));
    assert_eq!(row.get::<Option<bool>, _>(2), None);
    assert!(!row.get::<bool, _>(3));
    assert!(row.get::<bool, _>(4));
}
#[test]
fn explicit_savepoint_and_repository_delete_are_atomic() {
    let mut view = View::new().unwrap();
    view.db.begin();
    let repo = repository(&mut view, "generic");
    view.run("SAVEPOINT audit_emit", vec![]).unwrap();
    package(&mut view, &repo, "one.bin").unwrap();
    view.run("ROLLBACK TO SAVEPOINT audit_emit", vec![])
        .unwrap();
    view.run("RELEASE SAVEPOINT audit_emit", vec![]).unwrap();
    assert!(
        view.run("SELECT * FROM artifacts", vec![])
            .unwrap()
            .rows
            .is_empty()
    );
    package(&mut view, &repo, "two.bin").unwrap();
    view.run("DELETE FROM repositories WHERE id=$1", vec![repo.encode()])
        .unwrap();
    for t in ["artifacts", "repository_usage_ledger", "repositories"] {
        assert!(
            view.run(&format!("SELECT * FROM {t}"), vec![])
                .unwrap()
                .rows
                .is_empty()
        )
    }
}
#[cfg(feature = "test-support")]
#[test]
fn large_recursive_batch_and_correlated_key_lookup() {
    let mut view = View::new().unwrap();
    let repo = repository(&mut view, "docker");
    let sql="INSERT INTO artifacts (repository_id,path,name,size_bytes,checksum_sha256,storage_key,content_type)
 SELECT $1,'v2/app/manifests/t'||printf('%06d',i),'app',100+i,printf('%064d',i),'test/'||i,'application/octet-stream'
 FROM (WITH RECURSIVE nums(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM nums WHERE i<$2) SELECT i FROM nums) g";
    let n = 10001_i64;
    let r = view.run(sql, vec![repo.encode(), n.encode()]).unwrap();
    assert_eq!(r.changes, n as u64);
    let query = "SELECT count(*) FROM artifacts t WHERE EXISTS (SELECT 1 FROM artifacts la WHERE la.repository_id=t.repository_id AND la.path=t.path AND la.is_deleted=false)";
    assert_eq!(view.run(query, vec![]).unwrap().rows[0].get::<i64, _>(0), n);
}

#[test]
fn incus_staged_chunks_preserve_offsets_and_json_across_updates() {
    let mut view = View::new().unwrap();
    let repo = repository(&mut view, "incus");
    let user = view.run("INSERT INTO users (username,email) VALUES ('uploader','uploader@example.invalid') RETURNING id", vec![]).unwrap().rows[0].get::<String, _>(0);
    let id = uuid::Uuid::new_v4().to_string();
    view.run(
        "INSERT INTO incus_upload_sessions
        (id, repository_id, user_id, artifact_path, product, version, filename,
         bytes_received, storage_temp_path, staged_parts)
        VALUES ($1,$2,$3,'p/1/f','p','1','f',0,'temp','[]')",
        vec![id.encode(), repo.encode(), user.encode()],
    )
    .unwrap();
    let append = "UPDATE incus_upload_sessions SET
        staged_parts = CASE WHEN $2 > 0 THEN staged_parts || jsonb_build_array(
            jsonb_build_object('key', $3::text, 'offset', bytes_received, 'size', $2))
            ELSE staged_parts END,
        bytes_received = bytes_received + $2, updated_at = NOW()
        WHERE id = $1 AND status = 'receiving' AND staged_parts IS NOT NULL
        RETURNING bytes_received, staged_parts";
    for (size, key, total) in [(12, "first", 12), (0, "empty", 12), (9, "last", 21)] {
        let row = &view
            .run(append, vec![id.encode(), size.encode(), key.encode()])
            .unwrap()
            .rows[0];
        assert_eq!(row.get::<i32, _>(0), total);
    }
    let parts = view
        .run(
            "SELECT staged_parts FROM incus_upload_sessions WHERE id=$1",
            vec![id.encode()],
        )
        .unwrap()
        .rows[0]
        .get::<serde_json::Value, _>(0);
    assert_eq!(
        parts,
        serde_json::json!([{"key":"first","offset":0,"size":12},{"key":"last","offset":12,"size":9}])
    );
    view.run(
        "UPDATE incus_upload_sessions SET status='finalizing' WHERE id=$1",
        vec![id.encode()],
    )
    .unwrap();
    assert!(
        view.run(append, vec![id.encode(), 5.encode(), "late".encode()])
            .unwrap()
            .rows
            .is_empty()
    );
}

#[test]
fn catalog_winner_is_independent_of_upload_order() {
    // Exercise the same conditional upsert used by package ingestion.
    let cte = include_str!("../../src/services/package_service.rs")
        .split_once("const VERSION_UPSERT_CTE: &str = r#\"")
        .unwrap()
        .1
        .split_once("\"#")
        .unwrap()
        .0;
    let query = format!("{cte} SELECT size_bytes FROM upserted");
    let mut view = View::new().unwrap();
    let repo = repository(&mut view, "npm");
    let pkg = view
        .run(
            "INSERT INTO packages (repository_id,name,version)
             VALUES ($1,'library','1') RETURNING id",
            vec![repo.encode()],
        )
        .unwrap()
        .rows[0]
        .get::<String, _>(0);
    for (version, attempts) in [
        ("1", [("b", 20, true), ("a", 30, true), ("a", 10, true)]),
        ("2", [("a", 10, true), ("a", 30, false), ("b", 20, false)]),
    ] {
        for (sum, size, applied) in attempts {
            let rows = view
                .run(
                    &query,
                    vec![pkg.encode(), version.encode(), size.encode(), sum.encode()],
                )
                .unwrap()
                .rows;
            assert_eq!(rows.len(), usize::from(applied));
            if applied {
                assert_eq!(rows[0].get::<i32, _>(0), size);
            }
        }
    }
    let winners = view
        .run(
            "SELECT checksum_sha256, size_bytes FROM package_versions WHERE package_id=$1",
            vec![pkg.encode()],
        )
        .unwrap();
    assert_eq!(winners.rows.len(), 2);
    for winner in winners.rows {
        assert_eq!(winner.get::<String, _>(0), "a");
        assert_eq!(winner.get::<i32, _>(1), 10);
    }
}

/// The storage summary's per-row `regexp_replace` over many rows (2,000
/// files in 200 folders and 2 at the root), and the cached patterns behind it.
#[test]
fn per_row_regexp_replace_counts_the_parent_folders() {
    let mut view = View::new().unwrap();
    let repo = repository(&mut view, "generic");
    let sql = "INSERT INTO artifacts (repository_id,path,name,size_bytes,checksum_sha256,storage_key,content_type)
 SELECT $1,'org/f'||(i % 200)||'/file'||i||'.bin','f',i,printf('%064d',i),'k/'||i,'application/octet-stream'
 FROM (WITH RECURSIVE nums(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM nums WHERE i<$2) SELECT i FROM nums) g";
    view.run(sql, vec![repo.encode(), 2_000_i64.encode()])
        .unwrap();
    for top in ["top1.bin", "top2.bin"] {
        package(&mut view, &repo, top).unwrap();
    }
    let usage = "SELECT count(*)::bigint, \
        count(DISTINCT regexp_replace(path, '/[^/]*$', '')) FILTER (WHERE path LIKE '%/%')::bigint \
        FROM artifacts WHERE is_deleted = false";
    let row = &view.run(usage, vec![]).unwrap().rows[0];
    assert_eq!((row.get::<i64, _>(0), row.get::<i64, _>(1)), (2_002, 200));
    // The flags are part of the cached pattern.
    let row = &view
        .run(
            "SELECT regexp_replace('A/a', 'a', 'x', 'i'), regexp_replace('A/a', 'a', 'x'), \
                    regexp_replace('A/a', 'a', 'x', 'gi'), registry_match('v1.22.3', '[0-9]+\\.[0-9]+')",
            vec![],
        )
        .unwrap()
        .rows[0];
    assert_eq!(
        (0..4).map(|i| row.get::<String, _>(i)).collect::<Vec<_>>(),
        ["x/a", "A/x", "x/x", "1.22"]
    );
    // An invalid pattern still fails the statement, every time.
    for _ in 0..2 {
        assert!(
            view.run("SELECT regexp_replace('a', '(', '')", vec![])
                .is_err()
        );
    }
}

/// A join on a CTE or view puts the joined rows in a hash table once
/// (`Engine::hash_join`). It must return exactly what the nested loop does:
/// the same rows in the same order, for text, mixed numeric (`1 = 1.0`),
/// null and composite keys, extra non-`=` terms, and LEFT JOIN. Appending
/// `OR 1 = 0` leaves the meaning alone but has no top-level `=` term, so that
/// form still runs the nested loop and serves as the reference.
#[test]
fn a_hash_join_returns_what_the_nested_loop_returns() {
    let mut view = View::new().unwrap();
    let ctes = "WITH a AS (\
          SELECT 'x' AS k, 1 AS n, 1 AS v UNION ALL SELECT 'y', 2, 2 \
          UNION ALL SELECT NULL, 3, 3 UNION ALL SELECT 'X', 1.0, 4 \
          UNION ALL SELECT 'z', 4, 5 UNION ALL SELECT 'y', 2, 6 UNION ALL SELECT 'x', NULL, 7), \
        b AS (\
          SELECT 'y' AS k, 2.0 AS n, 10 AS w UNION ALL SELECT 'x', 1, 20 \
          UNION ALL SELECT 'x', 1, 30 UNION ALL SELECT NULL, 3, 40 \
          UNION ALL SELECT '1', 1, 50 UNION ALL SELECT 'x', 7, 60)";
    let mut run = |join: &str, on: &str| -> Vec<String> {
        let sql = format!("{ctes} SELECT a.v || ':' || coalesce(b.w, '-') FROM a {join} b ON {on}");
        view.run(&sql, vec![])
            .unwrap_or_else(|e| panic!("{sql}: {e}"))
            .rows
            .iter()
            .map(|r| r.get::<String, _>(0))
            .collect()
    };
    let on = [
        "b.k = a.k",
        "a.n = b.n",
        "a.k = b.k AND a.n = b.n",
        "a.k = b.k AND b.w > a.v * 5",
        "lower(a.k) = b.k",
        "a.n = b.k",
        "b.k = 'x' AND a.v = b.w / 10 - 1",
    ];
    for join in ["JOIN", "LEFT JOIN"] {
        for on in on {
            let hashed = run(join, on);
            assert_eq!(
                hashed,
                run(join, &format!("({on}) OR 1 = 0")),
                "{join} ON {on}"
            );
        }
    }
    // Not vacuous: the text key joins duplicates on both sides, in left order.
    assert_eq!(
        run("LEFT JOIN", "b.k = a.k"),
        [
            "1:20", "1:30", "1:60", "2:10", "3:-", "4:-", "5:-", "6:10", "7:20", "7:30", "7:60"
        ]
    );
    // An integer equals a real of the same value; text never equals a number.
    assert_eq!(
        run("JOIN", "a.n = b.n"),
        [
            "1:20", "1:30", "1:50", "2:10", "3:40", "4:20", "4:30", "4:50", "6:10"
        ]
    );
    assert_eq!(run("JOIN", "a.n = b.k"), Vec::<String>::new());
    // A derived table without LATERAL is computed once and joined the same
    // way, also when it reads a column of an enclosing query.
    let derived = [
        "SELECT a.v || ':' || coalesce(d.w, '-') FROM a \
         LEFT JOIN (SELECT k, max(w) AS w FROM b GROUP BY k) d ON {on}",
        "SELECT (SELECT count(*) FROM a JOIN (SELECT k FROM b WHERE b.w > o.w) d ON {on})::text FROM b o",
    ];
    let mut outputs = vec![];
    for sql in derived {
        let mut forms = vec![];
        for on in ["d.k = a.k", "(d.k = a.k) OR 1 = 0"] {
            let sql = format!("{ctes} {}", sql.replace("{on}", on));
            let rows = view
                .run(&sql, vec![])
                .unwrap_or_else(|e| panic!("{sql}: {e}"))
                .rows;
            forms.push(
                rows.iter()
                    .map(|r| r.get::<String, _>(0))
                    .collect::<Vec<_>>(),
            );
        }
        assert_eq!(forms[0], forms[1], "{sql}");
        outputs.push(forms.remove(0));
    }
    assert_eq!(
        outputs[0],
        ["1:60", "2:10", "3:-", "4:-", "5:-", "6:10", "7:60"]
    );
    // Per outer row: the pairs whose b row is heavier than the outer one.
    assert_eq!(outputs[1], ["6", "4", "2", "2", "2", "0"]);
    // A term reading the joined relation on both sides is no hash key, also
    // where an outer relation of the same name would let its left side
    // evaluate (to the outer row's value).
    let sql = format!(
        "{ctes} SELECT (SELECT count(*) FROM a JOIN b ON a.k = b.k AND b.k = lower(b.k))::bigint FROM b"
    );
    let counts: Vec<i64> = view
        .run(&sql, vec![])
        .unwrap()
        .rows
        .iter()
        .map(|r| r.get(0))
        .collect();
    assert_eq!(counts, [8; 6]);
    // A key that does not evaluate ('x' is no UUID), on either side, falls
    // back to evaluating ON on every pair, which fails the statement as before.
    for on in ["a.k = CAST(b.k AS UUID)", "CAST(a.k AS UUID) = b.k"] {
        for on in [on.to_string(), format!("({on}) OR 1 = 0")] {
            let sql = format!("{ctes} SELECT 1 FROM a JOIN b ON {on}");
            assert!(view.run(&sql, vec![]).is_err(), "{on}");
        }
    }
}

/// The storage-stats shape at scale: two CTEs of 2,000 rows joined on a text
/// key, which the nested loop takes 4,000,000 pairs to answer.
#[test]
fn a_hash_join_scales_with_the_rows_not_the_pairs() {
    let mut view = View::new().unwrap();
    let sql = "WITH RECURSIVE nums(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM nums WHERE i<$1), \
        a AS (SELECT 'k'||(i % 500) AS k, i AS v FROM nums), \
        b AS (SELECT 'k'||i AS k, i AS w FROM nums) \
        SELECT count(*)::bigint, sum(b.w)::bigint FROM a JOIN b ON b.k = a.k";
    let started = std::time::Instant::now();
    let row = &view.run(sql, vec![2_000_i64.encode()]).unwrap().rows[0];
    // Keys k1..k499 match one row of b each, four times over; k0 matches none.
    assert_eq!(
        (row.get::<i64, _>(0), row.get::<i64, _>(1)),
        (1_996, 4 * (499 * 500 / 2))
    );
    eprintln!("2,000 x 2,000 join: {:?}", started.elapsed());
}

#[test]
fn like_escapes_with_a_backslash_unless_told_otherwise() {
    let mut v = View::new().unwrap();
    let result = v
        .run(
            r"SELECT 'w/b_1.txt' LIKE $1, 'w/bx1.txt' LIKE $1, 'W/B_1.TXT' ILIKE $1,
                     'b%1' LIKE 'b\%1', 'bx1' LIKE 'b\%1',
                     'a\b' LIKE 'a\b' ESCAPE '', 'a\b' LIKE 'a\b', 'a!b' LIKE 'a!!b' ESCAPE '!',
                     (SELECT bool_and('b_1' LIKE p) FROM unnest($2::text[]) p) IS NOT FALSE",
            vec![
                r"w/b\_1.txt".to_string().encode(),
                vec![r"b\_1".to_string()].encode(),
            ],
        )
        .unwrap();
    for (i, expected) in [true, false, true, true, false, true, false, true, true]
        .into_iter()
        .enumerate()
    {
        assert_eq!(result.rows[0].get::<bool, _>(i), expected, "check {i}");
    }
}

#[test]
fn nested_json_fields_are_read_back_and_rewritten() {
    let mut v = View::new().unwrap();
    let repo = repository(&mut v, "generic");
    let id = package(&mut v, &repo, "servers/a/1/server.json").unwrap();
    let doc = serde_json::json!({"ingest": {"unresolved": [{"error": "x"}], "at": "t"}});
    v.run(
        "INSERT INTO artifact_metadata (artifact_id,format,metadata) VALUES($1,'mcp',$2)",
        vec![id.encode(), doc.encode()],
    )
    .unwrap();
    let read = |v: &mut View| {
        let row = v
            .run(
                "SELECT m.metadata->'ingest'->'unresolved', m.metadata->'ingest'->>'reResolveAttemptedAt' \
                 FROM artifacts a JOIN artifact_metadata m ON m.artifact_id = a.id WHERE a.id = $1",
                vec![id.encode()],
            )
            .unwrap()
            .rows
            .remove(0);
        (
            row.get::<Option<serde_json::Value>, _>(0),
            row.get::<Option<String>, _>(1),
        )
    };
    assert_eq!(
        read(&mut v),
        (Some(serde_json::json!([{"error": "x"}])), None)
    );
    for drop_ingest in [false, true] {
        if drop_ingest {
            v.run(
                "UPDATE artifact_metadata SET metadata = CASE WHEN a.name = 'other' \
                   THEN jsonb_set(jsonb_set(metadata, '{packages}', '[]'), '{ingest,unresolved}', '[]') \
                   ELSE metadata - 'ingest' END \
                 FROM artifacts a WHERE a.id = artifact_metadata.artifact_id AND a.repository_id = $1",
                vec![repo.encode()],
            )
            .unwrap();
            assert_eq!(read(&mut v), (None, None));
        }
        v.run(
            "UPDATE artifact_metadata SET metadata = jsonb_set(metadata, '{ingest}', \
             COALESCE(metadata->'ingest', '{}'::jsonb) || jsonb_build_object( \
               'unresolved', $2::jsonb, 'reResolveAttemptedAt', now()::text)) \
             WHERE artifact_id = $1",
            vec![id.encode(), serde_json::json!([{"error": "y"}]).encode()],
        )
        .unwrap();
        let (unresolved, at) = read(&mut v);
        assert_eq!(unresolved, Some(serde_json::json!([{"error": "y"}])));
        assert!(at.is_some(), "without ingest: {drop_ingest}");
    }
}

#[test]
fn a_purged_mcp_version_is_a_duplicate_key() {
    let mut v = View::new().unwrap();
    let repo = repository(&mut v, "mcp");
    let publish = |v: &mut View| {
        v.run(
            "INSERT INTO artifacts (repository_id,path,name,version,size_bytes,checksum_sha256,storage_key,content_type) \
             VALUES($1,'servers/a/1/server.json','a','1',2,$2,'k','application/json')",
            vec![repo.encode(), "b".repeat(64).encode()],
        )
    };
    publish(&mut v).unwrap();
    v.run("DELETE FROM artifacts", vec![]).unwrap();
    let err = publish(&mut v).err().unwrap();
    let fault = err.as_database_error().unwrap();
    assert!(fault.is_unique_violation(), "{err}");
    assert!(err.to_string().contains("duplicate key"), "{err}");
}

#[test]
fn aql_build_rows_unfold_the_published_modules() {
    let mut v = View::new().unwrap();
    let body = serde_json::json!({"modules": [{
        "artifacts": [{"sha256": "AA"}, {"name": "no checksum"}],
        "dependencies": [{"sha1": "BB"}]
    }]});
    let sql = r#"SELECT name, number, sha256, owner, dep FROM ( SELECT b.name, b.build_number::text AS number, ba.checksum_sha256 AS sha256, b.created_by AS owner, false AS dep FROM builds b JOIN build_artifacts ba ON ba.build_id = b.id UNION SELECT c.name, c.number, lower(a->>'sha256'), c.created_by, false FROM compat_build_info c, jsonb_array_elements(CASE jsonb_typeof(c.body->'modules') WHEN 'array' THEN c.body->'modules' ELSE '[]'::jsonb END) m, jsonb_array_elements(CASE jsonb_typeof(m->'artifacts') WHEN 'array' THEN m->'artifacts' ELSE '[]'::jsonb END) a WHERE a->>'sha256' IS NOT NULL UNION SELECT c.name, c.number, lower(COALESCE(d->>'sha256', d->>'sha1')), c.created_by, true FROM compat_build_info c, jsonb_array_elements(CASE jsonb_typeof(c.body->'modules') WHEN 'array' THEN c.body->'modules' ELSE '[]'::jsonb END) m, jsonb_array_elements(CASE jsonb_typeof(m->'dependencies') WHEN 'array' THEN m->'dependencies' ELSE '[]'::jsonb END) d WHERE COALESCE(d->>'sha256', d->>'sha1') IS NOT NULL ) rows WHERE (SELECT bool_and(name LIKE p) FROM unnest($1::text[]) p) IS NOT FALSE"#
        .replace(
            "compat_build_info c",
            "(SELECT 'b_1' AS name, '1' AS number, $2::jsonb AS body, NULL AS created_by) c",
        );
    let mut rows: Vec<(String, bool)> = v
        .run(
            &sql,
            vec![vec![r"b\_%".to_string()].encode(), body.encode()],
        )
        .unwrap()
        .rows
        .iter()
        .map(|r| (r.get(2), r.get(4)))
        .collect();
    rows.sort();
    assert_eq!(rows, [("aa".to_string(), false), ("bb".to_string(), true)]);
}

#[test]
fn jsonb_set_follows_the_path_and_keeps_documents() {
    let mut v = View::new().unwrap();
    let doc = serde_json::json!({"a": {"b": 1}, "list": [1, 2], "text": "plain"});
    for (expr, want) in [
        (
            "jsonb_set($1, '{a,b}', '2')",
            serde_json::json!({"a": {"b": 2}, "list": [1, 2], "text": "plain"}),
        ),
        (
            "jsonb_set(jsonb_set($1, '{list}', '[]'), '{a,c}', $2)",
            serde_json::json!({"a": {"b": 1, "c": {"k": "v"}}, "list": [], "text": "plain"}),
        ),
        (
            "jsonb_set($1, '{a}', COALESCE($1->'none', '{}'::jsonb) || jsonb_build_object('k', $2::jsonb))",
            serde_json::json!({"a": {"k": {"k": "v"}}, "list": [1, 2], "text": "plain"}),
        ),
        (
            "jsonb_set($1, '{a}', $1->'text')",
            serde_json::json!({"a": "plain", "list": [1, 2], "text": "plain"}),
        ),
        (
            "jsonb_set($1, '{list,-1}', to_jsonb('x'::text))",
            serde_json::json!({"a": {"b": 1}, "list": [1, "x"], "text": "plain"}),
        ),
        (
            "jsonb_set($1, '{a}', to_jsonb(true::boolean))",
            serde_json::json!({"a": true, "list": [1, 2], "text": "plain"}),
        ),
        (
            "jsonb_set($1, '{a}', 'null'::jsonb)",
            serde_json::json!({"a": null, "list": [1, 2], "text": "plain"}),
        ),
        // No parent, or a new key that may not be created: unchanged.
        ("jsonb_set($1, '{none,b}', '2')", doc.clone()),
        ("jsonb_set($1, '{new}', '2', false)", doc.clone()),
    ] {
        let got: serde_json::Value = v
            .run(
                &format!("SELECT {expr}, $2"),
                vec![doc.encode(), serde_json::json!({"k": "v"}).encode()],
            )
            .unwrap_or_else(|e| panic!("{expr}: {e}"))
            .rows[0]
            .get(0);
        assert_eq!(got, want, "{expr}");
    }
    let none: Option<serde_json::Value> = v
        .run("SELECT jsonb_set($1, '{a}', NULL)", vec![doc.encode()])
        .unwrap()
        .rows[0]
        .get(0);
    assert_eq!(none, None);
}

#[test]
fn a_unique_violation_is_reported_in_postgres_words() {
    let mut v = View::new().unwrap();
    repository(&mut v, "docker");
    let err = v
        .run("INSERT INTO repositories (name,key,repo_type,format,storage_path,visibility) VALUES ('Other','pkg','local','npm','/data','private')", vec![])
        .err()
        .unwrap();
    assert_eq!(
        err.to_string(),
        "error returned from database: duplicate key value violates unique constraint \"repositories_key_key\""
    );
    assert_eq!(
        err.as_database_error().unwrap().constraint(),
        Some("repositories_key_key")
    );
}

/// The lease is set by a rule on `recorded_at`. A claim that got the old lease
/// back could never release it, so uploads of that content were refused.
#[test]
fn returning_shows_what_the_tables_own_rules_changed() {
    let mut v = View::new().unwrap();
    let mut lease = |sql: &str, args| -> chrono::DateTime<chrono::Utc> {
        v.run(sql, args).unwrap().rows[0].get(0)
    };
    let first = lease(
        "INSERT INTO oci_gc_candidates (storage_key, storage_backend, recorded_at) \
         VALUES ('k','filesystem', NOW() - INTERVAL '3 days') RETURNING leased_at",
        vec![],
    );
    let claimed = lease(
        "UPDATE oci_gc_candidates SET recorded_at = NOW() WHERE storage_key = 'k' RETURNING leased_at",
        vec![],
    );
    assert!(claimed > first);
    let released = v
        .run(
            "UPDATE oci_gc_candidates SET leased_at = NULL WHERE leased_at = $1",
            vec![claimed.encode()],
        )
        .unwrap();
    assert_eq!(released.changes, 1);
}

#[test]
fn timestamps_in_an_array_equal_stored_timestamps() {
    let mut v = View::new().unwrap();
    let at = chrono::DateTime::from_timestamp(1_700_000_000, 0).unwrap();
    v.run(
        "INSERT INTO compat_build_info (name, number, started, body) VALUES ('b','7',$1,'{}')",
        vec![at.encode()],
    )
    .unwrap();
    let moved = v
        .run(
            "UPDATE compat_build_info SET name = 'c' WHERE (number, started) IN \
             (SELECT * FROM unnest($1::text[], $2::timestamptz[])) RETURNING number",
            vec![vec!["7".to_string()].encode(), vec![at].encode()],
        )
        .unwrap();
    assert_eq!(moved.rows.len(), 1);
    let stale = v
        .run(
            "SELECT count(*) FROM compat_build_info i CROSS JOIN \
             (SELECT * FROM unnest($1::text[], $2::timestamptz[]) AS b(kind, built_at)) b \
             WHERE i.started < b.built_at",
            vec![vec!["x".to_string()].encode(), vec![at].encode()],
        )
        .unwrap();
    assert_eq!(stale.rows[0].get::<i64, _>(0), 0);
}

#[test]
fn an_array_column_and_a_json_argument_nest_as_documents() {
    let mut v = View::new().unwrap();
    let repo = repository(&mut v, "pacman");
    let id = package(&mut v, &repo, "p.pkg").unwrap();
    v.run(
        "INSERT INTO artifact_metadata (artifact_id, format, metadata) \
         SELECT id, 'pacman', jsonb_build_object('parts', $2::jsonb) FROM artifacts WHERE id = $1",
        vec![
            id.encode(),
            serde_json::json!([{"storageKey": "g"}]).encode(),
        ],
    )
    .unwrap();
    v.run(
        "INSERT INTO pacman_file_lists (artifact_id, files) VALUES ($1, $2)",
        vec![id.encode(), vec!["usr/".to_string()].encode()],
    )
    .unwrap();
    let row = v
        .run(
            "SELECT am.metadata || jsonb_build_object('files', to_jsonb(fl.files)), \
                    am.metadata->'parts' @> jsonb_build_array(jsonb_build_object('storageKey', am.k)) \
             FROM (SELECT artifact_id, metadata, 'g' AS k FROM artifact_metadata) am \
             JOIN pacman_file_lists fl ON fl.artifact_id = am.artifact_id",
            vec![],
        );
    let joined = v
        .run(
            "SELECT am.metadata || jsonb_build_object('files', to_jsonb(fl.files)) \
             FROM artifact_metadata am JOIN pacman_file_lists fl ON fl.artifact_id = am.artifact_id",
            vec![],
        )
        .unwrap();
    assert_eq!(
        joined.rows[0].get::<serde_json::Value, _>(0),
        serde_json::json!({"parts": [{"storageKey": "g"}], "files": ["usr/"]})
    );
    assert!(row.unwrap().rows[0].get::<bool, _>(1));
}

#[test]
fn bytes_can_be_written_as_a_hex_literal() {
    let mut v = View::new().unwrap();
    v.run(
        "INSERT INTO signing_keys (name, key_type, public_key_pem, private_key_enc, algorithm) \
         VALUES ('k','rsa','pem','\\x0102','rsa2048')",
        vec![],
    )
    .unwrap();
    let read = |v: &mut View| -> Vec<u8> {
        v.run("SELECT private_key_enc FROM signing_keys", vec![])
            .unwrap()
            .rows[0]
            .get(0)
    };
    assert_eq!(read(&mut v), [1, 2]);
    v.run(
        "UPDATE signing_keys SET private_key_enc = '\\x00'::bytea",
        vec![],
    )
    .unwrap();
    assert_eq!(read(&mut v), [0]);
}

#[test]
fn text_with_a_nul_is_refused() {
    let mut v = View::new().unwrap();
    let err = v.run("SELECT $1", vec!["a\0b".encode()]).err().unwrap();
    assert_eq!(
        err.as_database_error().unwrap().code().as_deref(),
        Some("22021")
    );
}

/// Two repositories share one object: a fresh row of one protects the bytes
/// from a sweep of the other's aged row.
#[test]
fn a_fresh_sibling_row_keeps_its_object() {
    let mut v = View::new().unwrap();
    let a = repository(&mut v, "docker");
    let b: String = v
        .run("INSERT INTO repositories (name,key,repo_type,format,storage_path,visibility) VALUES ('B','b','local','docker','/data','private') RETURNING id", vec![])
        .unwrap()
        .rows[0]
        .get(0);
    v.run(
        "INSERT INTO oci_upload_cleanup_keys (repository_id, storage_key, created_at) \
         VALUES ($1, $3, NOW() - INTERVAL '48 hours'), ($2, $3, NOW())",
        vec![a.clone().encode(), b.encode(), "k".encode()],
    )
    .unwrap();
    let gc = include_str!("../../src/services/storage_gc_service.rs");
    let shared = gc
        .split_once("const CLEANUP_KEY_SHARED_LIVENESS_SQL: &str = r#\"")
        .unwrap()
        .1
        .split_once("\"#")
        .unwrap()
        .0;
    let done = v
        .run(
            &format!(
                "UPDATE oci_upload_cleanup_keys SET pending_delete_at = NOW() WHERE repository_id = $1{shared}"
            ),
            vec![a.encode()],
        )
        .unwrap();
    assert_eq!(done.changes, 0);
}

#[test]
fn intervals_scale_add_and_subtract_like_postgres() {
    let mut v = View::new().unwrap();
    let mut value = |sql: &str, args: Vec<Cell>| v.run(sql, args).unwrap().rows[0].data[0].clone();
    let at = |s: &str| s.encode();
    let base = "2026-03-01T12:00:00.000000Z";
    for (expr, want) in [
        ("$1 - INTERVAL '1 day'", "2026-02-28T12:00:00.000000Z"),
        (
            "$1 + interval '5 minutes 5 seconds'",
            "2026-03-01T12:05:05.000000Z",
        ),
        (
            "$1 - interval '1 minute' * 3",
            "2026-03-01T11:57:00.000000Z",
        ),
        (
            "$1 - (3 * INTERVAL '1 second')",
            "2026-03-01T11:59:57.000000Z",
        ),
        (
            "$1 - INTERVAL '1 day' + make_interval(secs => 2.5)",
            "2026-02-28T12:00:02.500000Z",
        ),
        (
            "COALESCE($1, now() + interval '9 seconds') + interval '3600 seconds'",
            "2026-03-01T13:00:00.000000Z",
        ),
    ] {
        assert_eq!(
            value(&format!("SELECT {expr}"), vec![base.encode()]),
            at(want),
            "{expr}"
        );
    }
    // An interval sent as a text parameter.
    assert_eq!(
        value(
            "SELECT $1::timestamptz - $2::interval",
            vec![base.encode(), "2 days".encode()]
        ),
        at("2026-02-27T12:00:00.000000Z")
    );
    let secs = value(
        "SELECT EXTRACT(EPOCH FROM ($1::timestamptz - $2::timestamptz))::bigint",
        vec![base.encode(), "2026-03-01T11:00:00.000001Z".encode()],
    );
    assert_eq!(i64::decode(&secs).unwrap(), 3600);
    assert_eq!(
        i64::decode(&value(
            "SELECT FLOOR(EXTRACT(EPOCH FROM GREATEST($1, $2)) * 1000)::BIGINT",
            vec![base.encode(), "2026-03-01T12:00:00.123999Z".encode()],
        ))
        .unwrap(),
        1_772_366_400_123
    );
    // now() - interval, scaled: this used to multiply the timestamp's text.
    let ago = value("SELECT now() - interval '1 minute' * $1", vec![2.encode()]);
    let ago = chrono::DateTime::<chrono::Utc>::decode(&ago).unwrap();
    assert!((118..=122).contains(&(chrono::Utc::now() - ago).num_seconds()));
    assert!(v.run("SELECT now() - interval '1 month'", vec![]).is_err());
}

#[test]
fn now_is_fixed_within_a_statement() {
    let mut v = View::new().unwrap();
    v.run(
        "INSERT INTO users (username,email) VALUES ('a','a'),('b','b'),('c','c')",
        vec![],
    )
    .unwrap();
    let r = v
        .run(
            "SELECT count(DISTINCT created_at) FROM users WHERE username IN ('a','b','c')",
            vec![],
        )
        .unwrap();
    assert_eq!(r.rows[0].get::<i64, _>(0), 1);
}

#[test]
fn row_values_compare_assign_and_slice() {
    let mut v = View::new().unwrap();
    let mut value = |sql: &str, args: Vec<Cell>| v.run(sql, args).unwrap().rows[0].data[0].clone();
    for (sql, want) in [
        ("SELECT (SELECT 1, NULL) IS DISTINCT FROM (1, NULL)", false),
        ("SELECT (SELECT 1, 2) IS DISTINCT FROM (1, NULL)", true),
        ("SELECT (1, 2) IS NOT DISTINCT FROM (1, 2)", true),
        (
            "SELECT (SELECT 1, 2 WHERE false) IS NOT DISTINCT FROM (NULL, NULL)",
            true,
        ),
    ] {
        assert_eq!(bool::decode(&value(sql, vec![])).unwrap(), want, "{sql}");
    }
    let list = || r#"["a","b","c"]"#.encode();
    assert_eq!(
        value("SELECT (COALESCE($1, '[]'))[1:2]", vec![list()]),
        r#"["a","b"]"#.encode()
    );
    assert_eq!(value("SELECT ($1)[2]", vec![list()]), "b".encode());
    assert_eq!(
        value("SELECT concat_ws('|', 'a', NULL, 'b')", vec![]),
        "a|b".encode()
    );
    assert_eq!(value("SELECT 999_999", vec![]), 999_999.encode());
    assert_eq!(
        value(
            "SELECT $1::jsonb - 'files'",
            vec![r#"{"a":1,"files":[2]}"#.encode()]
        ),
        r#"{"a":1}"#.encode()
    );

    let repo = repository(&mut v, "rpm");
    v.run(
        "UPDATE repositories SET (name, description) = (SELECT 'n', 'd') WHERE id = $1",
        vec![repo.encode()],
    )
    .unwrap();
    let r = v
        .run(
            "SELECT name, description FROM repositories WHERE id = $1",
            vec![repo.encode()],
        )
        .unwrap();
    assert_eq!(
        r.rows[0].get::<String, _>(0) + &r.rows[0].get::<String, _>(1),
        "nd"
    );
}

#[test]
fn update_returning_reads_the_joined_table() {
    let mut v = View::new().unwrap();
    let repo = repository(&mut v, "docker");
    let id = package(&mut v, &repo, "one.bin").unwrap();
    let r = v
        .run(
            "WITH candidate AS (SELECT a.id FROM artifacts a FOR UPDATE OF a SKIP LOCKED) \
             UPDATE artifacts u SET name = 'claimed' FROM candidate, repositories r \
             WHERE u.id = candidate.id AND r.id = u.repository_id \
             RETURNING u.id, u.name, r.key, r.storage_path",
            vec![],
        )
        .unwrap();
    assert_eq!(r.changes, 1);
    let row = &r.rows[0];
    assert_eq!(row.get::<String, _>(0), id);
    assert_eq!(row.get::<String, _>(1), "claimed");
    assert_eq!(row.get::<String, _>(2), "pkg");
    assert_eq!(row.get::<String, _>(3), "/data");
}

#[test]
fn recursive_terms_keep_the_column_names_of_the_first() {
    let mut v = View::new().unwrap();
    let r = v
        .run(
            "WITH RECURSIVE t AS (SELECT $1::int AS n UNION SELECT t.n + 1 FROM t WHERE t.n < 4) \
             SELECT count(*), max(x.n) FROM t x",
            vec![1.encode()],
        )
        .unwrap();
    assert_eq!(
        (r.rows[0].get::<i64, _>(0), r.rows[0].get::<i64, _>(1)),
        (4, 4)
    );
}

#[test]
fn epoch_is_the_zero_timestamp_in_a_timestamp_column() {
    let mut v = View::new().unwrap();
    let repo = repository(&mut v, "rpm");
    v.run("INSERT INTO rpm_repodata_roots (repository_id, root, dirty_since) VALUES ($1, 'x', 'epoch')", vec![repo.encode()]).unwrap();
    let r = v
        .run(
            "SELECT dirty_since FROM rpm_repodata_roots WHERE root = 'x' AND dirty_since < now()",
            vec![],
        )
        .unwrap();
    assert_eq!(
        r.rows[0]
            .get::<chrono::DateTime<chrono::Utc>, _>(0)
            .timestamp(),
        0
    );
}

#[test]
fn json_text_follows_postgres_for_booleans_and_list_positions() {
    let mut v = View::new().unwrap();
    let doc = r#"{"list":[{"sha":"abc"}],"on":true,"off":false}"#;
    let r = v
        .run(
            "SELECT d #>> '{list,0,sha}', d ->> 'on', \
             (d ->> 'on')::boolean, COALESCE((d ->> 'off')::boolean, true), \
             d ->> 'on' = 'true' FROM (SELECT $1::jsonb AS d) t",
            vec![doc.encode()],
        )
        .unwrap();
    let row = &r.rows[0];
    assert_eq!(row.get::<Option<String>, _>(0).as_deref(), Some("abc"));
    assert_eq!(row.get::<String, _>(1), "true");
    assert!(row.get::<bool, _>(2));
    assert!(!row.get::<bool, _>(3));
    assert!(row.get::<bool, _>(4));
}

#[test]
fn a_bare_date_is_midnight_in_a_timestamp_column() {
    let mut v = View::new().unwrap();
    let repo = repository(&mut v, "rpm");
    v.run("INSERT INTO rpm_repodata_roots (repository_id, root, dirty_since) VALUES ($1, 'x', '1999-01-01')", vec![repo.encode()]).unwrap();
    let r = v
        .run("SELECT dirty_since FROM rpm_repodata_roots", vec![])
        .unwrap();
    let at: chrono::DateTime<chrono::Utc> = r.rows[0].get(0);
    assert_eq!(at.to_rfc3339(), "1999-01-01T00:00:00+00:00");
}

#[test]
fn a_recorded_origin_cannot_be_cleared() {
    let mut v = View::new().unwrap();
    let repo = repository(&mut v, "generic");
    let id = package(&mut v, &repo, "a.bin").unwrap();
    for origin in ["NULL", "'{\"kind\":\"proxy\"}'"] {
        let r = v.run(
            &format!("UPDATE artifacts SET origin = {origin} WHERE id = $1"),
            vec![id.encode()],
        );
        assert!(r.is_err(), "{origin}");
    }
}

#[test]
fn a_date_cast_keeps_the_day() {
    let mut v = View::new().unwrap();
    let repo = repository(&mut v, "generic");
    package(&mut v, &repo, "a.bin").unwrap();
    let today = chrono::Utc::now().date_naive();
    let r = v
        .run(
            "SELECT created_at::date, (created_at AT TIME ZONE 'UTC')::date FROM artifacts \
             WHERE created_at::DATE BETWEEN $1 AND $1",
            vec![today.encode()],
        )
        .unwrap();
    assert_eq!(r.rows.len(), 1);
    assert_eq!(r.rows[0].get::<chrono::NaiveDate, _>(0), today);
    assert_eq!(r.rows[0].get::<chrono::NaiveDate, _>(1), today);
}

#[test]
fn a_join_counts_only_rows_with_a_partner() {
    let mut v = View::new().unwrap();
    let repo = repository(&mut v, "maven");
    let jar = package(&mut v, &repo, "g/a/1/a-1.jar").unwrap();
    package(&mut v, &repo, "g/a/1/a-1.jar.sha1").unwrap();
    package(&mut v, &repo, "g/a/maven-metadata.xml").unwrap();
    v.run(
        "INSERT INTO artifact_metadata (artifact_id, format, metadata) VALUES ($1, 'maven', '{}')",
        vec![jar.encode()],
    )
    .unwrap();
    let r = v
        .run(
            "SELECT COUNT(*) FROM artifacts a \
             JOIN artifact_metadata am ON am.artifact_id = a.id \
             WHERE a.repository_id = $1 \
               AND (a.path LIKE '%.sha1' OR a.path LIKE '%maven-metadata.xml')",
            vec![repo.encode()],
        )
        .unwrap();
    assert_eq!(r.rows[0].get::<i64, _>(0), 0);
}

#[test]
fn a_grant_without_actions_is_an_empty_list_however_it_was_written() {
    let mut v = View::new().unwrap();
    let grant = "INSERT INTO permissions (principal_type, principal_id, target_type, target_id, actions) \
                 VALUES ('user', $1, 'repository', $2, ";
    let id = || uuid::Uuid::new_v4().encode();
    v.run(&format!("{grant}'{{}}')"), vec![id(), id()]).unwrap();
    v.run(
        &format!("{grant}$3)"),
        vec![id(), id(), Vec::<String>::new().encode()],
    )
    .unwrap();
    v.run(&format!("{grant}'{{read}}')"), vec![id(), id()])
        .unwrap();
    let mut count = |filter: &str| {
        v.run(
            &format!("SELECT COUNT(*) FROM permissions p WHERE {filter}"),
            vec![],
        )
        .unwrap()
        .rows[0]
            .get::<i64, _>(0)
    };
    assert_eq!(count("p.actions <> '{}'"), 1);
    assert_eq!(count("actions = '{}'"), 2);
    assert_eq!(count("p.actions = '{read}'"), 1);
    assert_eq!(count("p.conditions = '{}'::jsonb"), 3);
}

#[test]
fn an_array_subquery_is_sorted_and_paged_by_row() {
    let mut v = View::new().unwrap();
    let repo = repository(&mut v, "generic");
    for path in ["c", "a", "d", "b"] {
        package(&mut v, &repo, path).unwrap();
    }
    let r = v
        .run(
            "WITH m AS (SELECT path FROM artifacts WHERE repository_id = $1) \
             SELECT (SELECT COUNT(*) FROM m), \
                    ARRAY(SELECT path FROM m ORDER BY path LIMIT $2 OFFSET $3), \
                    ARRAY(SELECT path FROM m ORDER BY path DESC), \
                    ARRAY(SELECT path FROM m ORDER BY path LIMIT 5 OFFSET 9)",
            vec![repo.encode(), 2_i64.encode(), 1_i64.encode()],
        )
        .unwrap();
    assert_eq!(r.rows[0].get::<i64, _>(0), 4);
    assert_eq!(r.rows[0].get::<Vec<String>, _>(1), ["b", "c"]);
    assert_eq!(r.rows[0].get::<Vec<String>, _>(2), ["d", "c", "b", "a"]);
    assert!(r.rows[0].get::<Vec<String>, _>(3).is_empty());

    let r = v
        .run(
            "SELECT ARRAY(SELECT a.path::text FROM artifacts a \
                          WHERE a.repository_id = r.id ORDER BY a.path) AS paths \
             FROM repositories r WHERE r.id = $1",
            vec![repo.encode()],
        )
        .unwrap();
    assert_eq!(r.rows[0].get::<Vec<String>, _>(0), ["a", "b", "c", "d"]);
}

#[test]
fn a_hashed_conflict_target_finds_the_live_decision() {
    let mut v = View::new().unwrap();
    let repo = repository(&mut v, "generic");
    let carry = "INSERT INTO finding_acknowledgements (lineage_id, repository_id, checksum_sha256, \
                     finding_class, advisory_key, component_key, component_version_key, \
                     max_severity_rank, reason, created_via) \
                 VALUES ($2, $1, 'c0', 'vulnerability', 'CVE-1', 'lodash', '4', 3, 'ok', 'promotion') \
                 ON CONFLICT (\
                     COALESCE(repository_id, '00000000-0000-0000-0000-000000000000'::uuid), \
                     checksum_sha256, finding_class, md5(advisory_key), md5(component_key), \
                     md5(component_version_key)) WHERE revoked_at IS NULL \
                 DO NOTHING RETURNING id";
    let mut run = || {
        v.run(carry, vec![repo.encode(), uuid::Uuid::new_v4().encode()])
            .unwrap()
            .rows
            .len()
    };
    assert_eq!(run(), 1);
    assert_eq!(run(), 0);
}

/// `'{}'` beside an array column is the empty list. The equality index and the
/// hash join key on the stored text, so they must leave such a value to the scan.
#[test]
fn an_array_literal_finds_its_rows_past_the_indexes() {
    let mut v = View::new().unwrap();
    let repo = repository(&mut v, "pacman");
    for (path, files) in [("a", vec![]), ("b", vec!["usr/".to_string()])] {
        let id = package(&mut v, &repo, path).unwrap();
        v.run(
            "INSERT INTO pacman_file_lists (artifact_id, files) VALUES ($1, $2)",
            vec![id.encode(), files.encode()],
        )
        .unwrap();
    }
    let mut count = |sql: &str, args| -> i64 { v.run(sql, args).unwrap().rows[0].get(0) };
    for literal in ["{}", "{usr/}"] {
        for (sql, args) in [
            (format!("files = '{literal}'"), vec![]),
            (format!("files = '{literal}' OR 1 = 0"), vec![]),
            ("files = $1".to_string(), vec![literal.to_string().encode()]),
        ] {
            let sql = format!("SELECT count(*) FROM pacman_file_lists WHERE {sql}");
            assert_eq!(count(&sql, args), 1, "{sql}");
        }
        let join = |on: &str| {
            format!(
                "SELECT count(*) FROM pacman_file_lists f JOIN (SELECT '{literal}' AS k) d ON {on}"
            )
        };
        assert_eq!(count(&join("f.files = d.k"), vec![]), 1);
        assert_eq!(count(&join("(f.files = d.k) OR 1 = 0"), vec![]), 1);
    }
    let changed = v
        .run(
            "UPDATE pacman_file_lists SET files = '{x}' WHERE files = '{}'",
            vec![],
        )
        .unwrap();
    assert_eq!(changed.changes, 1);
}
