use std::{env, path::PathBuf};

#[derive(Debug, Clone)]
pub struct SupervisorConfig {
    pub bind_host: String,
    pub bind_port: u16,
    pub target_host: String,
    pub target_port: u16,
    pub target_bin: String,
    pub target_package: String,
    pub target_cwd: PathBuf,
    pub check_interval_sec: u64,
    pub unhealthy_threshold: u32,
    pub restart_delay_sec: u64,
    pub target_log_file: PathBuf,
    pub orch_host: Option<String>,
    pub orch_db_path: Option<String>,
    pub orch_codex_bin: Option<String>,
    pub orch_port_start: Option<u16>,
    pub orch_port_end: Option<u16>,
    pub orch_shutdown_timeout_sec: Option<u64>,
}

impl SupervisorConfig {
    pub fn from_env() -> Self {
        let bind_host = env::var("SUP_BIND_HOST").unwrap_or_else(|_| "0.0.0.0".to_string());
        let bind_port = env::var("SUP_BIND_PORT")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(3925);
        let target_host = env::var("SUP_TARGET_HOST").unwrap_or_else(|_| "0.0.0.0".to_string());
        let target_port = env::var("SUP_TARGET_PORT")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(3025);
        let target_bin = env::var("SUP_TARGET_BIN")
            .unwrap_or_else(|_| "target/debug/codex_server.exe".to_string());
        let target_package =
            env::var("SUP_TARGET_PACKAGE").unwrap_or_else(|_| "codex_server".to_string());
        let target_cwd = env::var("SUP_TARGET_CWD")
            .map(PathBuf::from)
            .unwrap_or_else(|_| env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));
        let check_interval_sec = env::var("SUP_CHECK_INTERVAL_SEC")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(5);
        let unhealthy_threshold = env::var("SUP_UNHEALTHY_THRESHOLD")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(3);
        let restart_delay_sec = env::var("SUP_RESTART_DELAY_SEC")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(2);
        let target_log_file = env::var("SUP_TARGET_LOG_FILE")
            .map(PathBuf::from)
            .unwrap_or_else(|_| PathBuf::from("data/supervisor-rs/target.log"));
        let orch_host = env::var("ORCH_HOST").ok();
        let orch_db_path = env::var("ORCH_DB_PATH").ok();
        let orch_codex_bin = env::var("ORCH_CODEX_BIN").ok();
        let orch_port_start = env::var("ORCH_PORT_START")
            .ok()
            .and_then(|v| v.parse::<u16>().ok());
        let orch_port_end = env::var("ORCH_PORT_END")
            .ok()
            .and_then(|v| v.parse::<u16>().ok());
        let orch_shutdown_timeout_sec = env::var("ORCH_SHUTDOWN_TIMEOUT_SEC")
            .ok()
            .and_then(|v| v.parse::<u64>().ok());

        Self {
            bind_host,
            bind_port,
            target_host,
            target_port,
            target_bin,
            target_package,
            target_cwd,
            check_interval_sec,
            unhealthy_threshold,
            restart_delay_sec,
            target_log_file,
            orch_host,
            orch_db_path,
            orch_codex_bin,
            orch_port_start,
            orch_port_end,
            orch_shutdown_timeout_sec,
        }
    }

    pub fn bind_addr(&self) -> String {
        format!("{}:{}", self.bind_host, self.bind_port)
    }

    pub fn target_bind_url(&self) -> String {
        format!("http://{}:{}", self.target_host, self.target_port)
    }

    pub fn health_probe_host(&self) -> String {
        match self.target_host.as_str() {
            "0.0.0.0" => "127.0.0.1".to_string(),
            "::" => "::1".to_string(),
            _ => self.target_host.clone(),
        }
    }

    pub fn health_url(&self) -> String {
        format!("http://{}:{}/health", self.health_probe_host(), self.target_port)
    }
}
