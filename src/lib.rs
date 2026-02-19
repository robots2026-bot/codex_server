pub mod config;
pub mod db;
pub mod error;
pub mod models;
pub mod process_manager;
pub mod routes;
pub mod rpc;

use std::sync::Arc;

use axum::Router;
use sqlx::SqlitePool;

use crate::{config::AppConfig, process_manager::ProcessManager, rpc::RpcClient};

#[derive(Clone)]
pub struct AppState {
    pub pool: SqlitePool,
    pub process_manager: Arc<ProcessManager>,
    pub rpc_client: Arc<dyn RpcClient>,
}

pub fn build_router(state: AppState) -> Router {
    routes::router(state)
}

pub async fn build_state(config: &AppConfig) -> anyhow::Result<AppState> {
    let pool = db::connect_and_migrate(&config.database_path).await?;
    let process_manager = Arc::new(ProcessManager::new(
        config.codex_binary.clone(),
        config.port_range_start,
        config.port_range_end,
    ));
    let rpc_client = Arc::new(rpc::WebSocketRpcClient::new());

    Ok(AppState {
        pool,
        process_manager,
        rpc_client,
    })
}
