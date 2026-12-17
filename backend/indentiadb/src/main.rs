#[tokio::main]
async fn main() -> anyhow::Result<()> {
    arsenal_indentiadb::serve(async {
        let _ = tokio::signal::ctrl_c().await;
    })
    .await
}
