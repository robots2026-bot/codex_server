use std::{
    collections::VecDeque,
    fs::OpenOptions,
    io::Read,
    process::Stdio,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use anyhow::{Context, anyhow};
use serde::{Deserialize, Serialize};
use tokio::{
    process::{Child, Command},
    time::sleep,
};

use crate::config::SupervisorConfig;
#[cfg(windows)]
use windows_sys::Win32::{
    Foundation::CloseHandle,
    System::{
        JobObjects::{
            AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
            JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
            SetInformationJobObject,
        },
        Threading::{OpenProcess, PROCESS_SET_QUOTA, PROCESS_TERMINATE},
    },
};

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

#[derive(Debug, Clone, Serialize)]
pub struct SupervisorLogEntry {
    pub ts: u64,
    pub level: String,
    pub message: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct RuntimeConfigView {
    pub target_host: String,
    pub target_port: u16,
    pub target_bin: String,
    pub target_package: String,
    pub target_cwd: String,
    pub target_log_file: String,
    pub orch_host: Option<String>,
    pub orch_db_path: Option<String>,
    pub orch_codex_bin: Option<String>,
    pub orch_port_start: Option<u16>,
    pub orch_port_end: Option<u16>,
    pub orch_shutdown_timeout_sec: Option<u64>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct RuntimeConfigUpdate {
    pub target_host: Option<String>,
    pub target_port: Option<u16>,
    pub target_bin: Option<String>,
    pub target_package: Option<String>,
    pub target_cwd: Option<String>,
    pub target_log_file: Option<String>,
    pub orch_host: Option<String>,
    pub orch_db_path: Option<String>,
    pub orch_codex_bin: Option<String>,
    pub orch_port_start: Option<u16>,
    pub orch_port_end: Option<u16>,
    pub orch_shutdown_timeout_sec: Option<u64>,
}

pub struct SupervisorManager {
    cfg: SupervisorConfig,
    child: Option<Child>,
    #[cfg(windows)]
    job: usize,
    unhealthy_count: u32,
    restart_count: u64,
    last_restart: Option<RestartRecord>,
    health_client: reqwest::Client,
    last_spawn_command: String,
    logs: VecDeque<SupervisorLogEntry>,
}

const MAX_SUPERVISOR_LOG_ENTRIES: usize = 500;

impl SupervisorManager {
    pub fn new(cfg: SupervisorConfig) -> anyhow::Result<Self> {
        let health_client = reqwest::Client::builder()
            .timeout(Duration::from_secs(2))
            .no_proxy()
            .build()?;
        #[cfg(windows)]
        let job = create_kill_on_close_job()?;
        let mut manager = Self {
            cfg,
            child: None,
            #[cfg(windows)]
            job,
            unhealthy_count: 0,
            restart_count: 0,
            last_restart: None,
            health_client,
            last_spawn_command: String::new(),
            logs: VecDeque::new(),
        };
        manager.push_log("info", "supervisor manager initialized");
        Ok(manager)
    }

    pub async fn start(&mut self) -> anyhow::Result<()> {
        if self.is_running_process_alive().await {
            self.push_log("info", "start skipped: managed process already running");
            return Ok(());
        }
        if self.check_health().await {
            self.unhealthy_count = 0;
            self.push_log(
                "warn",
                "start skipped: target health is already OK but not managed by supervisor",
            );
            return Ok(());
        }

        let mut cmd = Command::new(&self.cfg.target_bin);
        self.apply_target_command_env(&mut cmd);
        self.last_spawn_command = format!(
            "ORCH_PORT={} {} (cwd={})",
            self.cfg.target_port,
            self.cfg.target_bin,
            self.cfg.target_cwd.display()
        );
        self.push_log(
            "info",
            format!("start requested: {}", self.last_spawn_command),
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

        let child = cmd.spawn().map_err(|err| {
            let msg = format!(
                "failed to spawn target: {} (cwd={}): {}",
                self.cfg.target_bin,
                self.cfg.target_cwd.display(),
                err
            );
            self.push_log("error", msg.clone());
            anyhow!(msg)
        })?;
        let pid = child.id();
        if let Some(pid_value) = pid {
            if let Err(err) = self.attach_child_to_job(pid_value) {
                self.push_log(
                    "error",
                    format!("failed to attach spawned process to job: {err}"),
                );
                let mut doomed = child;
                let _ = doomed.start_kill();
                let _ = doomed.wait().await;
                return Err(err);
            }
        } else {
            let msg = "spawned target without pid (cannot enforce parent-child job binding)";
            self.push_log("error", msg);
            let mut doomed = child;
            let _ = doomed.start_kill();
            let _ = doomed.wait().await;
            return Err(anyhow!(msg));
        }
        self.child = Some(child);
        self.unhealthy_count = 0;
        self.push_log(
            "info",
            format!(
                "start succeeded: pid={} port={}",
                pid.map_or_else(|| "unknown".to_string(), |v| v.to_string()),
                self.cfg.target_port
            ),
        );
        Ok(())
    }

    pub async fn stop(&mut self) -> anyhow::Result<()> {
        #[cfg(windows)]
        let mut had_managed_child = false;
        if let Some(mut child) = self.child.take() {
            #[cfg(windows)]
            {
                had_managed_child = true;
            }
            let pid = child.id();
            #[cfg(windows)]
            if let Some(pid_value) = pid {
                if let Err(err) = self.try_taskkill_tree(pid_value, false).await {
                    self.push_log(
                        "warn",
                        format!("graceful taskkill failed for pid={pid_value}: {err}"),
                    );
                    if let Err(force_err) = self.try_taskkill_tree(pid_value, true).await {
                        self.push_log(
                            "warn",
                            format!("forced taskkill failed for pid={pid_value}: {force_err}"),
                        );
                    }
                }
            }

            match tokio::time::timeout(Duration::from_secs(4), child.wait()).await {
                Ok(Ok(_)) => {}
                Ok(Err(err)) => {
                    self.push_log(
                        "warn",
                        format!("wait on managed process failed during stop: {err}"),
                    );
                }
                Err(_) => {
                    self.push_log(
                        "warn",
                        format!(
                            "managed process did not exit in time; forcing kill pid={}",
                            pid.map_or_else(|| "unknown".to_string(), |v| v.to_string())
                        ),
                    );
                    let _ = child.start_kill();
                    let _ = tokio::time::timeout(Duration::from_secs(2), child.wait()).await;
                }
            }
            self.push_log(
                "info",
                format!(
                    "stop issued for managed process pid={}",
                    pid.map_or_else(|| "unknown".to_string(), |v| v.to_string())
                ),
            );
        } else {
            self.push_log(
                "info",
                "stop requested while no managed process is tracked",
            );
        }
        self.unhealthy_count = 0;

        #[cfg(windows)]
        {
            if self.wait_until_target_port_released(Duration::from_secs(3)).await {
                return Ok(());
            }

            if had_managed_child {
                self.push_log(
                    "warn",
                    format!(
                        "target port {} still listening after managed stop; running cleanup",
                        self.cfg.target_port
                    ),
                );
            } else {
                self.push_log(
                    "warn",
                    format!(
                        "target port {} is listening without managed child; running cleanup",
                        self.cfg.target_port
                    ),
                );
            }
            let _ = self.stop_external_on_target_port().await;
            if self.wait_until_target_port_released(Duration::from_secs(3)).await {
                return Ok(());
            }

            self.push_log(
                "error",
                format!(
                    "stop finished but target port {} is still occupied",
                    self.cfg.target_port
                ),
            );
            return Err(anyhow!(
                "target port {} is still occupied after stop",
                self.cfg.target_port
            ));
        }

        #[cfg(not(windows))]
        Ok(())
    }

    pub async fn restart_takeover(&mut self, reason: &str) -> anyhow::Result<()> {
        self.push_log(
            "info",
            format!("restart takeover requested: reason={reason}"),
        );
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
            self.push_log("info", "manual health check passed");
        } else {
            self.unhealthy_count = self.unhealthy_count.saturating_add(1);
            self.push_log("warn", "manual health check failed");
        }
        healthy
    }

    pub async fn monitor_tick(&mut self) -> anyhow::Result<()> {
        if !self.is_running_process_alive().await {
            if self.check_health().await {
                if self.unhealthy_count > 0 {
                    self.push_log(
                        "info",
                        "monitor recovered: external target is healthy again",
                    );
                }
                self.unhealthy_count = 0;
                return Ok(());
            }
            self.unhealthy_count = self.unhealthy_count.saturating_add(1);
            if self.unhealthy_count == 1 || self.unhealthy_count == self.cfg.unhealthy_threshold {
                self.push_log(
                    "warn",
                    format!(
                        "monitor detected target down (not managed), unhealthy_count={}",
                        self.unhealthy_count
                    ),
                );
            }
            return Ok(());
        }

        if self.check_health().await {
            if self.unhealthy_count > 0 {
                self.push_log("info", "monitor recovered: managed target is healthy again");
            }
            self.unhealthy_count = 0;
            return Ok(());
        }

        self.unhealthy_count = self.unhealthy_count.saturating_add(1);
        if self.unhealthy_count == 1 || self.unhealthy_count == self.cfg.unhealthy_threshold {
            self.push_log(
                "warn",
                format!(
                    "monitor health check failed for managed target, unhealthy_count={} pid={}",
                    self.unhealthy_count,
                    self.child
                        .as_ref()
                        .and_then(|c| c.id())
                        .map_or_else(|| "unknown".to_string(), |v| v.to_string())
                ),
            );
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

    pub fn runtime_config(&self) -> RuntimeConfigView {
        RuntimeConfigView {
            target_host: self.cfg.target_host.clone(),
            target_port: self.cfg.target_port,
            target_bin: self.cfg.target_bin.clone(),
            target_package: self.cfg.target_package.clone(),
            target_cwd: self.cfg.target_cwd.display().to_string(),
            target_log_file: self.resolve_target_log_path().display().to_string(),
            orch_host: self.cfg.orch_host.clone(),
            orch_db_path: self.cfg.orch_db_path.clone(),
            orch_codex_bin: self.cfg.orch_codex_bin.clone(),
            orch_port_start: self.cfg.orch_port_start,
            orch_port_end: self.cfg.orch_port_end,
            orch_shutdown_timeout_sec: self.cfg.orch_shutdown_timeout_sec,
        }
    }

    pub fn update_runtime_config(
        &mut self,
        patch: RuntimeConfigUpdate,
    ) -> anyhow::Result<RuntimeConfigView> {
        if let Some(v) = patch.target_host {
            self.cfg.target_host = v.trim().to_string();
        }
        if let Some(v) = patch.target_port {
            self.cfg.target_port = v;
        }
        if let Some(v) = patch.target_bin {
            self.cfg.target_bin = v.trim().to_string();
        }
        if let Some(v) = patch.target_package {
            self.cfg.target_package = v.trim().to_string();
        }
        if let Some(v) = patch.target_cwd {
            let t = v.trim();
            if !t.is_empty() {
                self.cfg.target_cwd = std::path::PathBuf::from(t);
            }
        }
        if let Some(v) = patch.target_log_file {
            let t = v.trim();
            if !t.is_empty() {
                self.cfg.target_log_file = std::path::PathBuf::from(t);
            }
        }

        self.cfg.orch_host = normalize_optional_text(patch.orch_host);
        self.cfg.orch_db_path = normalize_optional_text(patch.orch_db_path);
        self.cfg.orch_codex_bin = normalize_optional_text(patch.orch_codex_bin);
        if patch.orch_port_start.is_some() {
            self.cfg.orch_port_start = patch.orch_port_start;
        }
        if patch.orch_port_end.is_some() {
            self.cfg.orch_port_end = patch.orch_port_end;
        }
        if patch.orch_shutdown_timeout_sec.is_some() {
            self.cfg.orch_shutdown_timeout_sec = patch.orch_shutdown_timeout_sec;
        }
        if let (Some(start), Some(end)) = (self.cfg.orch_port_start, self.cfg.orch_port_end) {
            if start > end {
                return Err(anyhow!(
                    "ORCH_PORT_START cannot be greater than ORCH_PORT_END"
                ));
            }
        }
        self.push_log(
            "info",
            format!(
                "runtime config updated: target={} cwd={}",
                self.cfg.target_bin,
                self.cfg.target_cwd.display()
            ),
        );
        Ok(self.runtime_config())
    }

    pub async fn rebuild(&mut self) -> OperationView {
        self.push_log("info", "rebuild requested");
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
        self.push_log("info", "redeploy requested");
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

    pub async fn repair_network_stack(&mut self) -> OperationView {
        self.push_log("warn", "network stack repair requested");

        #[cfg(windows)]
        {
            let mut output = String::new();
            let mut success = true;
            let mut warning = false;

            let (winsock_code, winsock_text) =
                match Self::run_command_capture_status("netsh", &["winsock", "reset"]).await {
                    Ok(v) => v,
                    Err(err) => {
                        self.push_log(
                            "error",
                            format!("network stack repair failed at winsock reset: {err:#}"),
                        );
                        return OperationView {
                            action: "repair_network_stack".to_string(),
                            success: false,
                            message: "failed to execute netsh winsock reset".to_string(),
                            output: format!("ERROR: {err:#}"),
                        };
                    }
                };
            output.push_str("[netsh winsock reset]\n");
            output.push_str(&winsock_text);
            output.push('\n');
            if winsock_code != 0 {
                success = false;
            }

            let (ip_code, ip_text) =
                match Self::run_command_capture_status("netsh", &["int", "ip", "reset"]).await {
                    Ok(v) => v,
                    Err(err) => {
                        self.push_log(
                            "error",
                            format!("network stack repair failed at ip reset: {err:#}"),
                        );
                        return OperationView {
                            action: "repair_network_stack".to_string(),
                            success: false,
                            message: "failed to execute netsh int ip reset".to_string(),
                            output: format!("{output}\nERROR: {err:#}"),
                        };
                    }
                };
            output.push_str("\n[netsh int ip reset]\n");
            output.push_str(&ip_text);

            let ip_text_lower = ip_text.to_ascii_lowercase();
            if ip_code != 0 {
                // Some Windows builds return non-zero with partial "Access is denied" lines but
                // still request reboot. Treat this as warning, not hard failure.
                if ip_text_lower.contains("restart the computer to complete this action")
                    || ip_text_lower.contains("restart the computer")
                {
                    warning = true;
                } else {
                    success = false;
                }
            }

            let message = if success && warning {
                "network stack repair executed with warnings; reboot is required".to_string()
            } else if success {
                "network stack repair commands executed; reboot is required".to_string()
            } else {
                "network stack repair command failed; check output and run supervisor as Administrator"
                    .to_string()
            };

            if success {
                self.push_log(
                    "warn",
                    "network stack repair commands executed; reboot required",
                );
            } else {
                self.push_log(
                    "error",
                    "network stack repair command failed (see operation output)",
                );
            }

            return OperationView {
                action: "repair_network_stack".to_string(),
                success,
                message,
                output,
            };
        }

        #[cfg(not(windows))]
        {
            self.push_log(
                "warn",
                "network stack repair requested on non-windows platform (unsupported)",
            );
            OperationView {
                action: "repair_network_stack".to_string(),
                success: false,
                message: "network stack repair is only supported on Windows".to_string(),
                output: String::new(),
            }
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

    async fn run_build(&mut self) -> anyhow::Result<String> {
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
            self.push_log("info", "build succeeded");
            return Ok(text);
        }
        self.push_log("error", format!("build failed: status={}", output.status));
        Err(anyhow!("cargo build failed with status {}", output.status))
    }

    async fn run_command_capture_status(program: &str, args: &[&str]) -> anyhow::Result<(i32, String)> {
        let output = Command::new(program)
            .args(args)
            .output()
            .await
            .with_context(|| format!("failed to execute: {} {}", program, args.join(" ")))?;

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
        if text.trim().is_empty() {
            text = "(no output)".to_string();
        }
        Ok((output.status.code().unwrap_or(-1), text))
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

    pub fn read_supervisor_log_tail(&self, max_entries: usize) -> Vec<SupervisorLogEntry> {
        let count = if max_entries == 0 {
            self.logs.len()
        } else {
            max_entries.min(self.logs.len())
        };
        self.logs
            .iter()
            .skip(self.logs.len().saturating_sub(count))
            .cloned()
            .collect()
    }

    fn resolve_target_log_path(&self) -> std::path::PathBuf {
        if self.cfg.target_log_file.is_absolute() {
            return self.cfg.target_log_file.clone();
        }
        self.cfg.target_cwd.join(&self.cfg.target_log_file)
    }

    async fn start_force_managed(&mut self) -> anyhow::Result<()> {
        if self.is_running_process_alive().await {
            self.push_log(
                "info",
                "start-force skipped: managed process already running",
            );
            return Ok(());
        }

        let mut cmd = Command::new(&self.cfg.target_bin);
        self.apply_target_command_env(&mut cmd);
        self.last_spawn_command = format!(
            "ORCH_PORT={} {} (cwd={})",
            self.cfg.target_port,
            self.cfg.target_bin,
            self.cfg.target_cwd.display()
        );
        self.push_log(
            "info",
            format!("start-force requested: {}", self.last_spawn_command),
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

        let child = cmd.spawn().map_err(|err| {
            let msg = format!(
                "failed to spawn target (force): {} (cwd={}): {}",
                self.cfg.target_bin,
                self.cfg.target_cwd.display(),
                err
            );
            self.push_log("error", msg.clone());
            anyhow!(msg)
        })?;
        let pid = child.id();
        if let Some(pid_value) = pid {
            if let Err(err) = self.attach_child_to_job(pid_value) {
                self.push_log(
                    "error",
                    format!("failed to attach spawned process to job: {err}"),
                );
                let mut doomed = child;
                let _ = doomed.start_kill();
                let _ = doomed.wait().await;
                return Err(err);
            }
        } else {
            let msg = "spawned target without pid (cannot enforce parent-child job binding)";
            self.push_log("error", msg);
            let mut doomed = child;
            let _ = doomed.start_kill();
            let _ = doomed.wait().await;
            return Err(anyhow!(msg));
        }
        self.child = Some(child);
        self.unhealthy_count = 0;
        self.push_log(
            "info",
            format!(
                "start-force succeeded: pid={} port={}",
                pid.map_or_else(|| "unknown".to_string(), |v| v.to_string()),
                self.cfg.target_port
            ),
        );
        Ok(())
    }

    fn apply_target_command_env(&self, cmd: &mut Command) {
        cmd.current_dir(&self.cfg.target_cwd)
            .env("ORCH_PORT", self.cfg.target_port.to_string());
        if let Some(v) = &self.cfg.orch_host {
            cmd.env("ORCH_HOST", v);
        }
        if let Some(v) = &self.cfg.orch_db_path {
            cmd.env("ORCH_DB_PATH", v);
        }
        if let Some(v) = &self.cfg.orch_codex_bin {
            cmd.env("ORCH_CODEX_BIN", v);
        }
        if let Some(v) = self.cfg.orch_port_start {
            cmd.env("ORCH_PORT_START", v.to_string());
        }
        if let Some(v) = self.cfg.orch_port_end {
            cmd.env("ORCH_PORT_END", v.to_string());
        }
        if let Some(v) = self.cfg.orch_shutdown_timeout_sec {
            cmd.env("ORCH_SHUTDOWN_TIMEOUT_SEC", v.to_string());
        }
    }

    #[cfg(windows)]
    async fn stop_external_on_target_port(&mut self) -> anyhow::Result<()> {
        let script = format!(
            "$port={}; $line=(netstat -ano -p tcp | Select-String -Pattern (':'+$port+'\\s+.*LISTENING\\s+')).Line | Select-Object -First 1; if (-not $line) {{ exit 0 }}; $targetPid=($line -split '\\s+')[-1]; if (-not $targetPid) {{ exit 0 }}; Stop-Process -Id $targetPid -ErrorAction SilentlyContinue; Start-Sleep -Milliseconds 600; if (Get-Process -Id $targetPid -ErrorAction SilentlyContinue) {{ Stop-Process -Id $targetPid -Force -ErrorAction SilentlyContinue }}",
            self.cfg.target_port
        );
        self.push_log(
            "warn",
            format!("attempting port takeover on {}", self.cfg.target_port),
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
            self.push_log(
                "info",
                format!("port takeover completed on {}", self.cfg.target_port),
            );
            return Ok(());
        }
        self.push_log(
            "error",
            format!("port takeover failed on {}", self.cfg.target_port),
        );
        Err(anyhow!(
            "failed to stop external process on port {}",
            self.cfg.target_port
        ))
    }

    #[cfg(windows)]
    async fn try_taskkill_tree(&mut self, pid: u32, force: bool) -> anyhow::Result<()> {
        let mut cmd = Command::new("taskkill");
        cmd.arg("/PID").arg(pid.to_string()).arg("/T");
        if force {
            cmd.arg("/F");
        }
        let output = cmd
            .output()
            .await
            .with_context(|| format!("failed to execute taskkill for pid {}", pid))?;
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
            self.push_log(
                "info",
                format!("taskkill completed for pid={} force={}", pid, force),
            );
            return Ok(());
        }
        Err(anyhow!(
            "taskkill failed for pid {} force={} status={} output={}",
            pid,
            force,
            output.status,
            text.trim()
        ))
    }

    #[cfg(windows)]
    async fn wait_until_target_port_released(&self, timeout: Duration) -> bool {
        let deadline = tokio::time::Instant::now() + timeout;
        loop {
            if !self.is_target_port_listening().await {
                return true;
            }
            if tokio::time::Instant::now() >= deadline {
                return false;
            }
            sleep(Duration::from_millis(250)).await;
        }
    }

    #[cfg(windows)]
    async fn is_target_port_listening(&self) -> bool {
        let output = Command::new("netstat")
            .args(["-ano", "-p", "tcp"])
            .output()
            .await;
        let Ok(output) = output else {
            return false;
        };
        if !output.status.success() {
            return false;
        }
        let text = String::from_utf8_lossy(&output.stdout);
        let needle = format!(":{}", self.cfg.target_port);
        text.lines()
            .any(|line| line.contains(&needle) && line.contains("LISTENING"))
    }

    #[cfg(not(windows))]
    async fn stop_external_on_target_port(&mut self) -> anyhow::Result<()> {
        // Best effort on non-Windows: try fuser if available.
        let target = format!("{}/tcp", self.cfg.target_port);
        let _ = Command::new("sh")
            .arg("-lc")
            .arg(format!("fuser -k {} >/dev/null 2>&1 || true", target))
            .status()
            .await;
        Ok(())
    }

    fn push_log(&mut self, level: &str, message: impl Into<String>) {
        self.logs.push_back(SupervisorLogEntry {
            ts: unix_now(),
            level: level.to_string(),
            message: message.into(),
        });
        while self.logs.len() > MAX_SUPERVISOR_LOG_ENTRIES {
            let _ = self.logs.pop_front();
        }
    }

    #[cfg(windows)]
    fn attach_child_to_job(&mut self, pid: u32) -> anyhow::Result<()> {
        let process = unsafe { OpenProcess(PROCESS_SET_QUOTA | PROCESS_TERMINATE, 0, pid) };
        if process.is_null() {
            return Err(anyhow!(
                "OpenProcess failed for pid {}: {}",
                pid,
                std::io::Error::last_os_error()
            ));
        }
        let ok = unsafe { AssignProcessToJobObject(self.job as _, process) } != 0;
        unsafe { CloseHandle(process) };
        if ok {
            self.push_log("info", format!("attached pid={} to kill-on-close job", pid));
            return Ok(());
        }
        Err(anyhow!(
            "AssignProcessToJobObject failed for pid {}: {}",
            pid,
            std::io::Error::last_os_error()
        ))
    }

    #[cfg(not(windows))]
    fn attach_child_to_job(&mut self, _pid: u32) -> anyhow::Result<()> {
        Ok(())
    }
}

#[cfg(windows)]
impl Drop for SupervisorManager {
    fn drop(&mut self) {
        if self.job != 0 {
            unsafe { CloseHandle(self.job as _) };
            self.job = 0;
        }
    }
}

#[cfg(windows)]
fn create_kill_on_close_job() -> anyhow::Result<usize> {
    let job = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
    if job.is_null() {
        return Err(anyhow!(
            "CreateJobObjectW failed: {}",
            std::io::Error::last_os_error()
        ));
    }

    let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { std::mem::zeroed() };
    info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
    let ok = unsafe {
        SetInformationJobObject(
            job,
            JobObjectExtendedLimitInformation,
            &mut info as *mut _ as *mut _,
            std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
        )
    } != 0;
    if ok {
        return Ok(job as usize);
    }

    unsafe { CloseHandle(job) };
    Err(anyhow!(
        "SetInformationJobObject(KILL_ON_JOB_CLOSE) failed: {}",
        std::io::Error::last_os_error()
    ))
}

fn normalize_optional_text(value: Option<String>) -> Option<String> {
    match value {
        Some(v) => {
            let t = v.trim();
            if t.is_empty() {
                None
            } else {
                Some(t.to_string())
            }
        }
        None => None,
    }
}

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}
