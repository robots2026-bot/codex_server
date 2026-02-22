mod config;
mod manager;
mod web;

use std::{
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};

use anyhow::Context;
use tokio::{
    net::TcpListener,
    sync::{Mutex, oneshot},
    time::Duration,
};
use tracing::info;
use tracing_subscriber::fmt::{format::Writer, time::FormatTime};

use crate::{config::SupervisorConfig, manager::SupervisorManager, web::AppState};

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_timer(ChinaTime)
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "supervisor=info".into()),
        )
        .init();

    let cfg = SupervisorConfig::from_env();
    let manager = Arc::new(Mutex::new(SupervisorManager::new(cfg.clone())?));
    let (shutdown_tx, shutdown_rx) = oneshot::channel::<()>();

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
        shutdown_tx: Arc::new(Mutex::new(Some(shutdown_tx))),
    };
    let app = web::router(app_state);
    let addr = cfg.bind_addr();
    let listener = TcpListener::bind(&addr)
        .await
        .with_context(|| format!("failed to bind {addr}"))?;

    info!(
        "supervisor listening on http://{} (target bind {}, health probe {}, monitor-only mode)",
        addr,
        cfg.target_bind_url(),
        cfg.health_url()
    );
    let manager_for_shutdown = Arc::clone(&manager);
    let shutdown = async move {
        tokio::select! {
            _ = shutdown_signal() => {},
            _ = async {
                let _ = shutdown_rx.await;
            } => {},
        }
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

#[derive(Debug, Clone, Copy)]
struct ChinaTime;

impl FormatTime for ChinaTime {
    fn format_time(&self, w: &mut Writer<'_>) -> std::fmt::Result {
        const CN_OFFSET_SEC: i64 = 8 * 3600;
        let now = match SystemTime::now().duration_since(UNIX_EPOCH) {
            Ok(v) => v.as_secs() as i64,
            Err(_) => 0,
        };
        let cn = now + CN_OFFSET_SEC;
        let days = cn.div_euclid(86_400);
        let sec_of_day = cn.rem_euclid(86_400);
        let (year, month, day) = civil_from_days(days);
        let hour = sec_of_day / 3_600;
        let minute = (sec_of_day % 3_600) / 60;
        let second = sec_of_day % 60;
        write!(
            w,
            "{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}+08:00"
        )
    }
}

fn civil_from_days(days_since_unix_epoch: i64) -> (i32, u32, u32) {
    let z = days_since_unix_epoch + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = mp + if mp < 10 { 3 } else { -9 };
    let year = y + if m <= 2 { 1 } else { 0 };
    (year as i32, m as u32, d as u32)
}
