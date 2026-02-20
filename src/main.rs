use std::{
    net::SocketAddr,
    process::Command,
    time::{Duration, Instant},
};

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
                    if let Err(kill_err) = kill_process_tree(pid) {
                        warn!("taskkill for pid {} failed during takeover: {}", pid, kill_err);
                    }
                } else {
                    warn!(
                        "port {} is in use but netstat did not yield a concrete pid; fallback takeover will be attempted",
                        addr
                    );
                }
                if let Err(ps_err) = takeover_port_with_powershell(addr.port()) {
                    warn!(
                        "powershell fallback takeover for port {} failed: {}",
                        addr.port(),
                        ps_err
                    );
                }
                return bind_listener_with_retry(addr, Duration::from_secs(6)).await;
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

async fn bind_listener_with_retry(addr: SocketAddr, total_timeout: Duration) -> anyhow::Result<TcpListener> {
    let deadline = Instant::now() + total_timeout;
    loop {
        match TcpListener::bind(addr).await {
            Ok(listener) => return Ok(listener),
            Err(err) if err.kind() == std::io::ErrorKind::AddrInUse && Instant::now() < deadline => {
                tokio::time::sleep(Duration::from_millis(250)).await;
            }
            Err(err) if err.kind() == std::io::ErrorKind::AddrInUse => {
                let owner = describe_listening_owner(addr.port()).unwrap_or_else(|| "unknown".to_string());
                return Err(anyhow::anyhow!(
                    "failed to bind {} after takeover attempts (timeout {:?}); owner={}; err={}",
                    addr,
                    total_timeout,
                    owner,
                    err
                ));
            }
            Err(err) => return Err(err.into()),
        }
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

#[cfg(windows)]
fn takeover_port_with_powershell(port: u16) -> anyhow::Result<()> {
    let script = format!(
        "$port={port}; \
         $line=(netstat -ano -p tcp | Select-String -Pattern (':'+$port+'\\s+.*LISTENING\\s+')).Line | Select-Object -First 1; \
         if (-not $line) {{ exit 0 }}; \
         $pid=($line -split '\\s+')[-1]; \
         if (-not $pid) {{ exit 0 }}; \
         Stop-Process -Id $pid -ErrorAction SilentlyContinue; \
         Start-Sleep -Milliseconds 500; \
         if (Get-Process -Id $pid -ErrorAction SilentlyContinue) {{ Stop-Process -Id $pid -Force -ErrorAction SilentlyContinue }}; \
         exit 0"
    );
    let status = Command::new("powershell")
        .args(["-NoProfile", "-NonInteractive", "-Command", &script])
        .status()
        .context("failed to execute powershell takeover helper")?;
    if status.success() {
        return Ok(());
    }
    Err(anyhow::anyhow!(
        "powershell takeover helper exited with status {}",
        status
    ))
}

#[cfg(windows)]
fn describe_listening_owner(port: u16) -> Option<String> {
    let output = Command::new("netstat")
        .args(["-ano", "-p", "tcp"])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&output.stdout);
    let needle = format!(":{port}");
    text.lines()
        .find(|line| line.contains(&needle) && line.contains("LISTENING"))
        .map(|line| line.trim().to_string())
}

#[cfg(not(windows))]
fn describe_listening_owner(_port: u16) -> Option<String> {
    None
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
