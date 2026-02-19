mod config;
mod manager;
mod web;

use std::sync::Arc;

use anyhow::Context;
use tokio::{net::TcpListener, sync::Mutex, time::Duration};
use tracing::info;

use crate::{config::SupervisorConfig, manager::SupervisorManager, web::AppState};

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "supervisor=info".into()),
        )
        .init();

    let cfg = SupervisorConfig::from_env();
    let manager = Arc::new(Mutex::new(SupervisorManager::new(cfg.clone())?));

    {
        let mut guard = manager.lock().await;
        guard.start().await.context("initial start failed")?;
    }

    let monitor_manager = Arc::clone(&manager);
    let monitor_interval = Duration::from_secs(cfg.check_interval_sec);
    tokio::spawn(async move {
        let mut ticker = tokio::time::interval(monitor_interval);
        loop {
            ticker.tick().await;
            let mut m = monitor_manager.lock().await;
            if let Err(err) = m.monitor_tick().await {
                tracing::error!("monitor tick error: {err}");
            }
        }
    });

    let app_state = AppState {
        manager: Arc::clone(&manager),
    };
    let app = web::router(app_state);
    let addr = cfg.bind_addr();
    let listener = TcpListener::bind(&addr)
        .await
        .with_context(|| format!("failed to bind {addr}"))?;

    info!(
        "supervisor listening on http://{} (target health {})",
        addr,
        cfg.health_url()
    );
    let manager_for_shutdown = Arc::clone(&manager);
    let shutdown = async move {
        shutdown_signal().await;
        let mut guard = manager_for_shutdown.lock().await;
        if let Err(err) = guard.stop().await {
            tracing::error!("failed to stop managed process during shutdown: {err}");
        }
    };

    axum::serve(listener, app)
        .with_graceful_shutdown(shutdown)
        .await?;
    Ok(())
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

    info!("shutdown signal received, stopping supervisor gracefully");
}
