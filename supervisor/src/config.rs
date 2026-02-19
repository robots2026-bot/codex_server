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
}

impl SupervisorConfig {
    pub fn from_env() -> Self {
        let bind_host = env::var("SUP_BIND_HOST").unwrap_or_else(|_| "127.0.0.1".to_string());
        let bind_port = env::var("SUP_BIND_PORT")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(3911);
        let target_host = env::var("SUP_TARGET_HOST").unwrap_or_else(|_| "127.0.0.1".to_string());
        let target_port = env::var("SUP_TARGET_PORT")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(3011);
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
        }
    }

    pub fn bind_addr(&self) -> String {
        format!("{}:{}", self.bind_host, self.bind_port)
    }

    pub fn health_url(&self) -> String {
        format!("http://{}:{}/health", self.target_host, self.target_port)
    }
}
