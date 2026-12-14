//! Start the native Arke service; requires an explicit export directory.
use std::path::PathBuf;
use std::sync::Arc;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    env_logger::init();
    let mut root = None;
    let mut state = arke_platform::paths::roaming_file("web");
    let mut listen = "127.0.0.1:3000".to_owned();
    let mut assets = PathBuf::from("web/dist");
    let mut terminal = true;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--root" => root = args.next().map(PathBuf::from),
            "--state" => {
                state = Some(
                    args.next()
                        .map(PathBuf::from)
                        .ok_or_else(|| anyhow::anyhow!("Missing --state directory"))?,
                );
            }
            "--ephemeral" => state = None,
            "--no-terminal" => terminal = false,
            "--listen" => {
                listen = args
                    .next()
                    .ok_or_else(|| anyhow::anyhow!("Missing --listen address"))?;
            }
            "--assets" => {
                assets = args
                    .next()
                    .map(PathBuf::from)
                    .ok_or_else(|| anyhow::anyhow!("Missing --assets directory"))?;
            }
            _ => anyhow::bail!(
                "Usage: arke-server --root DIR [--listen 127.0.0.1:3000] [--assets web/dist] [--state DIR | --ephemeral] [--no-terminal]"
            ),
        }
    }
    let root = root.ok_or_else(|| anyhow::anyhow!("--root is required"))?;
    let mut service = arke_server::Service::with_state(&root, state.as_deref())?;
    if !terminal {
        service = service.without_terminals();
    }
    let service = Arc::new(service);
    let listener = tokio::net::TcpListener::bind(&listen).await?;
    log::info!("Arke service listening on {}", listener.local_addr()?);
    axum::serve(listener, arke_server::router(service, &assets))
        .with_graceful_shutdown(async {
            if let Err(error) = tokio::signal::ctrl_c().await {
                log::error!("shutdown signal: {error}");
            }
        })
        .await?;
    Ok(())
}
