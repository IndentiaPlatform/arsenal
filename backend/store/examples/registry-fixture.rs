//! Local helper for integration scripts. There is intentionally no arbitrary query mode.
use arsenal_store::{query, query_scalar, StorePool};
use std::env;
use uuid::Uuid;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<_> = env::args().skip(1).collect();
    let pool = StorePool::connect(&env::var("INDENTIADB_URL")?).await?;
    let fixture = |key: &str| {
        [
            "s3-redirect-test-",
            "azure-redirect-test-",
            "gcs-redirect-test-",
            "sts-test-",
        ]
        .iter()
        .any(|prefix| key.starts_with(prefix))
    };
    match args
        .iter()
        .map(String::as_str)
        .collect::<Vec<_>>()
        .as_slice()
    {
        ["check"] => {
            let _: i64 = query_scalar("SELECT 1").fetch_one(&pool).await?;
        }
        ["oidc", field] => {
            let value:String=match *field {
                "count"=>query_scalar::<_,i64>("SELECT count(*) FROM oidc_configs").fetch_one(&pool).await?.to_string(),
                "encrypted"=>query_scalar::<_,bool>("SELECT length(client_secret_encrypted)>0 AND client_secret_encrypted<>'artifact-keeper-secret' FROM oidc_configs LIMIT 1").fetch_one(&pool).await?.to_string(),
                "id" | "attribute_mapping" | "issuer_url" | "name"=>query_scalar(format!("SELECT {field} FROM oidc_configs LIMIT 1")).fetch_one(&pool).await?,
                _=>return Err("unexpected fixture field".into())
            };
            println!("{value}");
        }
        ["storage", key, backend] if fixture(key) && matches!(*backend, "s3" | "azure" | "gcs") => {
            let _:Uuid=query_scalar("UPDATE repositories SET storage_backend=$1,storage_path=CASE WHEN key LIKE 'sts-test-%' THEN storage_path ELSE key END WHERE key=$2 RETURNING id").bind(*backend).bind(*key).fetch_one(&pool).await?;
        }
        ["artifact", key, path, field]
            if fixture(key) && matches!(*field, "storage_key" | "id") =>
        {
            let value:String=query_scalar(format!("SELECT a.{field} FROM artifacts a JOIN repositories r ON r.id=a.repository_id WHERE r.key=$1 AND a.path=$2 AND NOT a.is_deleted LIMIT 1")).bind(*key).bind(*path).fetch_one(&pool).await?;
            println!("{value}");
        }
        ["seed", key, size, digest, storage] if key.starts_with("sts-test-") => {
            let _:Uuid=query_scalar("INSERT INTO artifacts (repository_id,path,name,version,size_bytes,checksum_sha256,content_type,storage_key)
                SELECT id,'test-pkg/1.0.0/test-artifact.txt','test-artifact.txt','1.0.0',$2,$3,'text/plain',$4 FROM repositories WHERE key=$1 RETURNING id")
                .bind(*key).bind(size.parse::<i64>()?).bind(*digest).bind(*storage).fetch_one(&pool).await?;
        }
        ["cleanup", key] if fixture(key) => {
            let mut tx = pool.begin().await?;
            query("DELETE FROM artifacts WHERE repository_id IN (SELECT id FROM repositories WHERE key=$1)").bind(*key).execute(&mut *tx).await?;
            query("DELETE FROM repositories WHERE key=$1")
                .bind(*key)
                .execute(&mut *tx)
                .await?;
            tx.commit().await?;
        }
        ["maven-proof", suffix, action]
            if !suffix.is_empty() && suffix.bytes().all(|b| b.is_ascii_digit()) =>
        {
            let a = format!("mvn-a-{suffix}");
            let b = format!("mvn-b-{suffix}");
            match *action {
                "grant" => {
                    let _:Uuid=query_scalar("INSERT INTO role_assignments (user_id,role_id,repository_id)
                        SELECT u.id,r.id,repo.id FROM users u,roles r,repositories repo
                        WHERE u.username=$1 AND r.name='developer' AND repo.key=$2 RETURNING user_id")
                        .bind(format!("alice-{suffix}")).bind(a).fetch_one(&pool).await?;
                }
                "storage" => {
                    let repos:Vec<String>=query_scalar("SELECT key||' -> '||storage_backend FROM repositories WHERE key IN ($1,$2)")
                        .bind(a).bind(b).fetch_all(&pool).await?;
                    for repo in repos {
                        println!("{repo}");
                    }
                }
                "delete" => {
                    let key = format!("maven/com/victim/mod/3.0-{suffix}/mod-3.0-{suffix}.jar");
                    let result=query("UPDATE artifacts SET is_deleted=true WHERE storage_key=$1 AND repository_id IN (SELECT id FROM repositories WHERE key=$2)")
                        .bind(key).bind(b).execute(&pool).await?;
                    println!("{}", result.rows_affected());
                }
                _ => return Err("unexpected proof step".into()),
            }
        }
        _ => return Err("unsupported fixture operation or non-test repository".into()),
    }
    Ok(())
}
