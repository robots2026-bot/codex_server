use std::net::SocketAddr;

use codex_server::{build_router, build_state, config::AppConfig};
use tokio::net::TcpListener;
use tracing::info;
use tracing_subscriber::{EnvFilter, fmt};

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    init_tracing();
    let config = AppConfig::from_env();
    let state = build_state(&config).await?;
    let app = build_router(state);
    let addr: SocketAddr = config.bind_addr;
    let listener = TcpListener::bind(addr).await?;
    info!("listening on http://{}", addr);
    axum::serve(listener, app)
        .with_graceful_shutdown(shutdown_signal())
        .await?;
    Ok(())
}

fn init_tracing() {
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info"));
    fmt().with_env_filter(filter).init();
}

async fn shutdown_signal() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        let mut term =
            signal(SignalKind::terminate()).expect("failed to install SIGTERM signal handler");
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {},
            _ = term.recv() => {},
        }
    }

    #[cfg(windows)]
    {
        use tokio::signal::windows;
        let mut ctrl_break =
            windows::ctrl_break().expect("failed to install CTRL_BREAK signal handler");
        let mut ctrl_close =
            windows::ctrl_close().expect("failed to install CTRL_CLOSE signal handler");
        let mut ctrl_shutdown =
            windows::ctrl_shutdown().expect("failed to install CTRL_SHUTDOWN signal handler");
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {},
            _ = ctrl_break.recv() => {},
            _ = ctrl_close.recv() => {},
            _ = ctrl_shutdown.recv() => {},
        }
    }

    #[cfg(not(any(unix, windows)))]
    {
        let _ = tokio::signal::ctrl_c().await;
    }

    info!("shutdown signal received, stopping server gracefully");
}
