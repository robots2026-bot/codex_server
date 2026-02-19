use std::{
    fs::OpenOptions,
    io::Read,
    process::Stdio,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use anyhow::{Context, anyhow};
use serde::Serialize;
use tokio::{
    process::{Child, Command},
    time::sleep,
};

use crate::config::SupervisorConfig;

#[derive(Debug, Clone, Serialize)]
pub struct RestartRecord {
    pub ts: u64,
    pub reason: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct StatusView {
    pub running: bool,
    pub managed_by_supervisor: bool,
    pub pid: Option<u32>,
    pub healthy: bool,
    pub unhealthy_count: u32,
    pub restart_count: u64,
    pub last_restart: Option<RestartRecord>,
    pub target_port: u16,
    pub target_bin: String,
    pub target_package: String,
    pub target_cwd: String,
    pub target_log_file: String,
    pub last_spawn_command: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct OperationView {
    pub action: String,
    pub success: bool,
    pub message: String,
    pub output: String,
}

pub struct SupervisorManager {
    cfg: SupervisorConfig,
    child: Option<Child>,
    unhealthy_count: u32,
    restart_count: u64,
    last_restart: Option<RestartRecord>,
    health_client: reqwest::Client,
    last_spawn_command: String,
}

impl SupervisorManager {
    pub fn new(cfg: SupervisorConfig) -> anyhow::Result<Self> {
        let health_client = reqwest::Client::builder()
            .timeout(Duration::from_secs(2))
            .no_proxy()
            .build()?;
        Ok(Self {
            cfg,
            child: None,
            unhealthy_count: 0,
            restart_count: 0,
            last_restart: None,
            health_client,
            last_spawn_command: String::new(),
        })
    }

    pub async fn start(&mut self) -> anyhow::Result<()> {
        if self.is_running_process_alive().await {
            return Ok(());
        }
        if self.check_health().await {
            self.unhealthy_count = 0;
            return Ok(());
        }

        let mut cmd = Command::new(&self.cfg.target_bin);
        cmd.current_dir(&self.cfg.target_cwd)
            .env("ORCH_PORT", self.cfg.target_port.to_string());
        self.last_spawn_command = format!(
            "ORCH_PORT={} {} (cwd={})",
            self.cfg.target_port,
            self.cfg.target_bin,
            self.cfg.target_cwd.display()
        );

        let log_path = self.resolve_target_log_path();
        if let Some(parent) = log_path.parent() {
            std::fs::create_dir_all(parent).ok();
        }
        let stdout_file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&log_path)
            .with_context(|| format!("failed to open target log file {}", log_path.display()))?;
        let stderr_file = stdout_file
            .try_clone()
            .with_context(|| format!("failed to clone log file {}", log_path.display()))?;
        cmd.stdout(Stdio::from(stdout_file));
        cmd.stderr(Stdio::from(stderr_file));

        let child = cmd.spawn().with_context(|| {
            format!(
                "failed to spawn target: {} (cwd={})",
                self.cfg.target_bin,
                self.cfg.target_cwd.display()
            )
        })?;
        self.child = Some(child);
        self.unhealthy_count = 0;
        Ok(())
    }

    pub async fn stop(&mut self) -> anyhow::Result<()> {
        if let Some(child) = &mut self.child {
            let _ = child.start_kill();
            let _ = child.wait().await;
        }
        self.child = None;
        self.unhealthy_count = 0;
        Ok(())
    }

    pub async fn restart(&mut self, reason: &str) -> anyhow::Result<()> {
        self.stop().await?;
        sleep(Duration::from_secs(self.cfg.restart_delay_sec)).await;
        self.start().await?;
        self.restart_count += 1;
        self.last_restart = Some(RestartRecord {
            ts: unix_now(),
            reason: reason.to_string(),
        });
        Ok(())
    }

    pub async fn restart_takeover(&mut self, reason: &str) -> anyhow::Result<()> {
        let managed_running = self.is_running_process_alive().await;
        if !managed_running && self.check_health().await {
            self.stop_external_on_target_port().await?;
        }
        self.stop().await?;
        sleep(Duration::from_secs(self.cfg.restart_delay_sec)).await;
        self.start_force_managed().await?;
        self.restart_count += 1;
        self.last_restart = Some(RestartRecord {
            ts: unix_now(),
            reason: reason.to_string(),
        });
        Ok(())
    }

    pub async fn manual_health_check(&mut self) -> bool {
        let healthy = self.check_health().await;
        if healthy {
            self.unhealthy_count = 0;
        } else {
            self.unhealthy_count = self.unhealthy_count.saturating_add(1);
        }
        healthy
    }

    pub async fn monitor_tick(&mut self) -> anyhow::Result<()> {
        if !self.is_running_process_alive().await {
            if self.check_health().await {
                self.unhealthy_count = 0;
                return Ok(());
            }
            self.restart("process_exited").await?;
            return Ok(());
        }

        if self.check_health().await {
            self.unhealthy_count = 0;
            return Ok(());
        }

        self.unhealthy_count = self.unhealthy_count.saturating_add(1);
        if self.unhealthy_count >= self.cfg.unhealthy_threshold {
            self.restart("health_unhealthy").await?;
            self.unhealthy_count = 0;
        }
        Ok(())
    }

    pub async fn status(&mut self) -> StatusView {
        let managed_running = self.is_running_process_alive().await;
        let external_healthy = self.check_health().await;
        let running = managed_running || external_healthy;
        let pid = self.child.as_ref().and_then(|c| c.id());
        let healthy = running && external_healthy;
        StatusView {
            running,
            managed_by_supervisor: managed_running,
            pid,
            healthy,
            unhealthy_count: self.unhealthy_count,
            restart_count: self.restart_count,
            last_restart: self.last_restart.clone(),
            target_port: self.cfg.target_port,
            target_bin: self.cfg.target_bin.clone(),
            target_package: self.cfg.target_package.clone(),
            target_cwd: self.cfg.target_cwd.display().to_string(),
            target_log_file: self.resolve_target_log_path().display().to_string(),
            last_spawn_command: self.last_spawn_command.clone(),
        }
    }

    pub async fn rebuild(&mut self) -> OperationView {
        match self.run_build().await {
            Ok(output) => OperationView {
                action: "rebuild".to_string(),
                success: true,
                message: "build succeeded".to_string(),
                output,
            },
            Err(err) => OperationView {
                action: "rebuild".to_string(),
                success: false,
                message: err.to_string(),
                output: String::new(),
            },
        }
    }

    pub async fn redeploy(&mut self) -> OperationView {
        let managed_running = self.is_running_process_alive().await;
        if !managed_running && self.check_health().await {
            let _ = self.stop_external_on_target_port().await;
        }

        if let Err(err) = self.stop().await {
            return OperationView {
                action: "redeploy".to_string(),
                success: false,
                message: format!("stop failed: {err}"),
                output: String::new(),
            };
        }

        let output = match self.run_build().await {
            Ok(v) => v,
            Err(err) => {
                return OperationView {
                    action: "redeploy".to_string(),
                    success: false,
                    message: format!("build failed: {err}"),
                    output: String::new(),
                };
            }
        };

        if let Err(err) = self.start_force_managed().await {
            return OperationView {
                action: "redeploy".to_string(),
                success: false,
                message: format!("start failed: {err}"),
                output,
            };
        }

        self.restart_count = self.restart_count.saturating_add(1);
        self.last_restart = Some(RestartRecord {
            ts: unix_now(),
            reason: "manual_redeploy".to_string(),
        });

        OperationView {
            action: "redeploy".to_string(),
            success: true,
            message: "redeploy succeeded".to_string(),
            output,
        }
    }

    async fn is_running_process_alive(&mut self) -> bool {
        let Some(child) = &mut self.child else {
            return false;
        };
        match child.try_wait() {
            Ok(Some(_)) => {
                self.child = None;
                false
            }
            Ok(None) => true,
            Err(_) => {
                self.child = None;
                false
            }
        }
    }

    async fn check_health(&self) -> bool {
        match self.health_client.get(self.cfg.health_url()).send().await {
            Ok(resp) if resp.status().is_success() => match resp.text().await {
                Ok(text) => text.trim() == "ok",
                Err(_) => false,
            },
            _ => false,
        }
    }

    async fn run_build(&self) -> anyhow::Result<String> {
        let output = Command::new("cargo")
            .arg("build")
            .arg("-p")
            .arg(&self.cfg.target_package)
            .current_dir(&self.cfg.target_cwd)
            .output()
            .await
            .with_context(|| {
                format!(
                    "failed to execute cargo build in {}",
                    self.cfg.target_cwd.display()
                )
            })?;

        let mut text = String::new();
        if !output.stdout.is_empty() {
            text.push_str(&String::from_utf8_lossy(&output.stdout));
        }
        if !output.stderr.is_empty() {
            if !text.is_empty() {
                text.push('\n');
            }
            text.push_str(&String::from_utf8_lossy(&output.stderr));
        }

        if output.status.success() {
            return Ok(text);
        }
        Err(anyhow!("cargo build failed with status {}", output.status))
    }

    pub fn read_target_log_tail(&self, max_chars: usize) -> String {
        let path = self.resolve_target_log_path();
        let mut file = match OpenOptions::new().read(true).open(&path) {
            Ok(f) => f,
            Err(_) => return String::new(),
        };
        let mut buf = String::new();
        if file.read_to_string(&mut buf).is_err() {
            return String::new();
        }
        if buf.len() <= max_chars {
            return buf;
        }
        let start = buf.len() - max_chars;
        buf[start..].to_string()
    }

    fn resolve_target_log_path(&self) -> std::path::PathBuf {
        if self.cfg.target_log_file.is_absolute() {
            return self.cfg.target_log_file.clone();
        }
        self.cfg.target_cwd.join(&self.cfg.target_log_file)
    }

    async fn start_force_managed(&mut self) -> anyhow::Result<()> {
        if self.is_running_process_alive().await {
            return Ok(());
        }

        let mut cmd = Command::new(&self.cfg.target_bin);
        cmd.current_dir(&self.cfg.target_cwd)
            .env("ORCH_PORT", self.cfg.target_port.to_string());
        self.last_spawn_command = format!(
            "ORCH_PORT={} {} (cwd={})",
            self.cfg.target_port,
            self.cfg.target_bin,
            self.cfg.target_cwd.display()
        );

        let log_path = self.resolve_target_log_path();
        if let Some(parent) = log_path.parent() {
            std::fs::create_dir_all(parent).ok();
        }
        let stdout_file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&log_path)
            .with_context(|| format!("failed to open target log file {}", log_path.display()))?;
        let stderr_file = stdout_file
            .try_clone()
            .with_context(|| format!("failed to clone log file {}", log_path.display()))?;
        cmd.stdout(Stdio::from(stdout_file));
        cmd.stderr(Stdio::from(stderr_file));

        let child = cmd.spawn().with_context(|| {
            format!(
                "failed to spawn target: {} (cwd={})",
                self.cfg.target_bin,
                self.cfg.target_cwd.display()
            )
        })?;
        self.child = Some(child);
        self.unhealthy_count = 0;
        Ok(())
    }

    #[cfg(windows)]
    async fn stop_external_on_target_port(&self) -> anyhow::Result<()> {
        let script = format!(
            "$port={}; $line=(netstat -ano -p tcp | Select-String -Pattern (':'+$port+'\\s+.*LISTENING\\s+')).Line | Select-Object -First 1; if (-not $line) {{ exit 0 }}; $targetPid=($line -split '\\s+')[-1]; if (-not $targetPid) {{ exit 0 }}; Stop-Process -Id $targetPid -ErrorAction SilentlyContinue; Start-Sleep -Milliseconds 600; if (Get-Process -Id $targetPid -ErrorAction SilentlyContinue) {{ Stop-Process -Id $targetPid -Force -ErrorAction SilentlyContinue }}",
            self.cfg.target_port
        );
        let status = Command::new("powershell")
            .arg("-NoProfile")
            .arg("-NonInteractive")
            .arg("-Command")
            .arg(script)
            .status()
            .await
            .context("failed to execute port takeover command")?;
        if status.success() {
            return Ok(());
        }
        Err(anyhow!(
            "failed to stop external process on port {}",
            self.cfg.target_port
        ))
    }

    #[cfg(not(windows))]
    async fn stop_external_on_target_port(&self) -> anyhow::Result<()> {
        // Best effort on non-Windows: try fuser if available.
        let target = format!("{}/tcp", self.cfg.target_port);
        let _ = Command::new("sh")
            .arg("-lc")
            .arg(format!("fuser -k {} >/dev/null 2>&1 || true", target))
            .status()
            .await;
        Ok(())
    }
}

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}
