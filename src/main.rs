use std::{net::SocketAddr, process::Command, time::Duration};

use anyhow::Context;
use codex_server::{build_router, build_state, config::AppConfig};
use tokio::net::TcpListener;
use tracing::{info, warn};
use tracing_subscriber::{EnvFilter, fmt};

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    init_tracing();
    let config = AppConfig::from_env();
    let state = build_state(&config).await?;
    let process_manager = state.process_manager.clone();
    let app = build_router(state);
    let addr: SocketAddr = config.bind_addr;
    let listener = bind_listener_with_optional_takeover(addr).await?;
    info!("listening on http://{}", addr);
    let shutdown_timeout_sec = std::env::var("ORCH_SHUTDOWN_TIMEOUT_SEC")
        .ok()
        .and_then(|v| v.parse::<u64>().ok())
        .unwrap_or(8);
    let pm_for_shutdown = process_manager.clone();
    let shutdown = async move {
        shutdown_signal().await;
        match tokio::time::timeout(
            Duration::from_secs(shutdown_timeout_sec),
            pm_for_shutdown.stop_all(),
        )
        .await
        {
            Ok(Ok(())) => {}
            Ok(Err(err)) => {
                warn!("failed to stop all managed instances during shutdown: {err:#}");
            }
            Err(_) => {
                warn!(
                    "graceful shutdown timed out after {}s; forcing process exit path",
                    shutdown_timeout_sec
                );
            }
        }
    };
    axum::serve(listener, app)
        .with_graceful_shutdown(shutdown)
        .await?;
    if let Err(err) = process_manager.stop_all().await {
        warn!("post-shutdown stop_all reported error: {err:#}");
    }
    Ok(())
}

fn init_tracing() {
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info"));
    fmt().with_env_filter(filter).init();
}

async fn bind_listener_with_optional_takeover(addr: SocketAddr) -> anyhow::Result<TcpListener> {
    match TcpListener::bind(addr).await {
        Ok(listener) => return Ok(listener),
        Err(err) if err.kind() == std::io::ErrorKind::AddrInUse => {
            if !env_flag_enabled("ORCH_TAKEOVER") {
                return Err(anyhow::anyhow!(
                    "port {} is already in use; set ORCH_TAKEOVER=1 to force takeover",
                    addr
                ));
            }

            #[cfg(windows)]
            {
                if let Some(pid) = find_listening_pid(addr.port())? {
                    if pid == std::process::id() {
                        return Err(anyhow::anyhow!(
                            "port {} is already used by current process (pid {})",
                            addr,
                            pid
                        ));
                    }
                    warn!("taking over {} by terminating pid {}", addr, pid);
                    kill_process_tree(pid)?;
                    tokio::time::sleep(Duration::from_millis(500)).await;
                    return TcpListener::bind(addr)
                        .await
                        .with_context(|| format!("failed to bind {addr} after takeover"));
                }
                return Err(anyhow::anyhow!(
                    "port {} is in use but could not resolve owning pid for takeover",
                    addr
                ));
            }

            #[cfg(not(windows))]
            {
                return Err(anyhow::anyhow!(
                    "port {} is in use; ORCH_TAKEOVER is currently only implemented on windows",
                    addr
                ));
            }
        }
        Err(err) => Err(err.into()),
    }
}

fn env_flag_enabled(name: &str) -> bool {
    matches!(
        std::env::var(name)
            .ok()
            .as_deref()
            .map(|v| v.trim().to_ascii_lowercase()),
        Some(v) if matches!(v.as_str(), "1" | "true" | "yes" | "on")
    )
}

#[cfg(windows)]
fn find_listening_pid(port: u16) -> anyhow::Result<Option<u32>> {
    let output = Command::new("netstat")
        .args(["-ano", "-p", "tcp"])
        .output()
        .context("failed to execute netstat")?;
    if !output.status.success() {
        return Err(anyhow::anyhow!(
            "netstat failed with status {}",
            output.status
        ));
    }
    let text = String::from_utf8_lossy(&output.stdout);
    let needle = format!(":{port}");
    for line in text.lines() {
        if !line.contains(&needle) || !line.contains("LISTENING") {
            continue;
        }
        let pid = line.split_whitespace().last().and_then(|v| v.parse::<u32>().ok());
        if pid.is_some() {
            return Ok(pid);
        }
    }
    Ok(None)
}

#[cfg(windows)]
fn kill_process_tree(pid: u32) -> anyhow::Result<()> {
    let status = Command::new("taskkill")
        .args(["/PID", &pid.to_string(), "/T", "/F"])
        .status()
        .with_context(|| format!("failed to execute taskkill for pid {pid}"))?;
    if status.success() {
        return Ok(());
    }
    Err(anyhow::anyhow!(
        "taskkill failed for pid {} with status {}",
        pid,
        status
    ))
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
