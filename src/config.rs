use std::{env, net::SocketAddr};

#[derive(Debug, Clone)]
pub struct AppConfig {
    pub bind_addr: SocketAddr,
    pub database_path: String,
    pub codex_binary: String,
    pub port_range_start: u16,
    pub port_range_end: u16,
}

impl AppConfig {
    pub fn from_env() -> Self {
        let host = env::var("ORCH_HOST").unwrap_or_else(|_| "127.0.0.1".to_string());
        let port = env::var("ORCH_PORT")
            .ok()
            .and_then(|s| s.parse::<u16>().ok())
            .unwrap_or(3000);
        let bind_addr: SocketAddr = format!("{host}:{port}")
            .parse()
            .unwrap_or(([127, 0, 0, 1], 3000).into());

        let database_path =
            env::var("ORCH_DB_PATH").unwrap_or_else(|_| "data/orchestrator.db".to_string());
        let codex_binary = env::var("ORCH_CODEX_BIN").unwrap_or_else(|_| "codex".to_string());
        let port_range_start = env::var("ORCH_PORT_START")
            .ok()
            .and_then(|v| v.parse::<u16>().ok())
            .unwrap_or(18081);
        let port_range_end = env::var("ORCH_PORT_END")
            .ok()
            .and_then(|v| v.parse::<u16>().ok())
            .unwrap_or(18199);

        Self {
            bind_addr,
            database_path,
            codex_binary,
            port_range_start,
            port_range_end,
        }
    }
}
