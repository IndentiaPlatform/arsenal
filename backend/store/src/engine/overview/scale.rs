//! Opt-in index benchmark. This excludes IndentiaDB synchronization, HTTP,
//! repository discovery, ACL evaluation and package coordinate parsing.
use super::*;
use crate::{Encode, view::View};
use std::{sync::Arc, time::Instant};

#[test]
#[ignore = "allocates a synthetic catalog of one million rows"]
fn overview_index_scale() {
    let mut view = View::new().unwrap();
    let state = &mut view.db.state;
    let fields = &CAT.tables["artifacts"].fields;
    let col = |key: &str| fields.iter().position(|v| v == key).unwrap();
    let mut row = vec![Cell::Null; fields.len()];
    let repo = Uuid::new_v4();
    row[col("repository_id")] = repo.encode();
    row[col("size_bytes")] = 100_i64.encode();
    row[col("is_deleted")] = false.encode();
    let (path, updated, digest) = (col("path"), col("updated_at"), col("checksum_sha256"));
    let mut previous = 0;
    for n in [100_000_i64, 1_000_000] {
        let data = Arc::make_mut(state.tables.get_mut("artifacts").unwrap());
        for i in previous..n {
            row[path] = format!("tool-{}/v{}/file.zip", i % 1000, i / 1000).encode();
            row[updated] = DateTime::<Utc>::from_timestamp(1_700_000_000 + i, 0)
                .unwrap()
                .encode();
            row[digest] = format!("{i:064x}").encode();
            data.insert(i, Arc::new(row.clone()));
        }
        let cold = Instant::now();
        let index = Overview::rebuild(state, Section::Publications).unwrap();
        let storage = Overview::rebuild(state, Section::Storage).unwrap();
        let rebuild = cold.elapsed();
        let mut times = Vec::with_capacity(1000);
        for _ in 0..1000 {
            let since = Instant::now();
            let totals = std::hint::black_box(storage.totals.clone());
            assert_eq!(totals.binaries_count, n);
            let mut visits = 0;
            // Distinct names and timestamps for the first fifteen files.
            index
                .visit(state, &[repo], false, &mut |_, _, item| {
                    let Publication::File { path, .. } = item else {
                        panic!()
                    };
                    assert!(path.starts_with("tool-"));
                    visits += 1;
                    visits == 15
                })
                .unwrap();
            assert_eq!(visits, 15);
            times.push(since.elapsed());
        }
        times.sort_unstable();
        println!(
            "rows={n} rebuild={rebuild:?} reads=1000 candidates=15 p50={:?} p95={:?} p99={:?}",
            times[499], times[949], times[989]
        );
        previous = n;
    }
}

#[test]
#[ignore = "walks over two million property rows"]
fn package_catalog_keeps_the_last_property() {
    let repo = Uuid::new_v4();
    let row = |table: &str, values: &[(&str, Cell)]| {
        let fields = &CAT.tables[table].fields;
        let mut row = vec![Cell::Null; fields.len()];
        for (key, value) in values {
            row[fields.iter().position(|k| k == key).unwrap()] = value.clone();
        }
        Arc::new(row)
    };
    let ignored = row(
        "compat_properties",
        &[("repository_id", repo.encode()), ("key", "ignore".encode())],
    );
    let mut props = super::super::Rows::default();
    for id in 0..2_000_000 {
        props.insert(id, ignored.clone());
    }
    props.insert(
        2_000_000,
        row(
            "compat_properties",
            &[
                ("repository_id", repo.encode()),
                ("key", "npm.name".encode()),
                ("path", "/last.tgz".encode()),
                ("value", "last".encode()),
            ],
        ),
    );
    let file = row(
        "artifacts",
        &[
            ("repository_id", repo.encode()),
            ("path", "last.tgz".encode()),
            ("is_deleted", false.encode()),
            ("size_bytes", 42i64.encode()),
            ("updated_at", Utc::now().encode()),
        ],
    );
    let mut files = super::super::Rows::default();
    files.insert(1, file);
    let catalog = PackageCatalog {
        files: Arc::new(files),
        props: Arc::new(props),
        tags: Default::default(),
    };
    let mut seen = 0;
    catalog
        .visit(
            &[repo].into(),
            &HashSet::new(),
            &["npm.name".to_string()].into(),
            |_, item| {
                let PackageRecord::File { properties, .. } = item else {
                    panic!()
                };
                assert_eq!(properties["npm.name"], ["last"]);
                seen += 1;
            },
        )
        .unwrap();
    assert_eq!(seen, 1);
}
