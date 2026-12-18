//! Read a local freeze-time snapshot from stdin. Never open the source database.
use arsenal_store::archive;
use std::env;
#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args = env::args().skip(1).collect::<Vec<_>>();
    match args.as_slice() {
        [flag] if flag == "--export-query" => print!("{}", archive::source_query()),
        [flag, name] if flag == "--new-tenant" && name == &env::var("ARSENAL_TENANT")? => {
            let n = archive::import(&env::var("INDENTIADB_URL")?, name, std::io::stdin().lock())
                .await?;
            eprintln!("Verified {n} registry rows in {name}");
        }
        _ => return Err("Use --export-query or --new-tenant NAME matching ARSENAL_TENANT".into()),
    }
    Ok(())
}
