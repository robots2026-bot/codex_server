use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
    sync::Arc,
};

use anyhow::Context;
use async_trait::async_trait;
use tokio::{process::Command, sync::Mutex};

use crate::models::InstanceRecord;

#[derive(Debug, Clone)]
pub struct RunningInfo {
    pub pid: u32,
    pub port: u16,
    pub ws_url: String,
}

struct ProcessEntry {
    child: Box<dyn ChildHandle>,
    port: u16,
}

#[async_trait]
pub trait ChildHandle: Send {
    async fn kill(&mut self) -> anyhow::Result<()>;
    fn pid(&self) -> u32;
}

#[async_trait]
pub trait Spawner: Send + Sync {
    async fn spawn(
        &self,
        codex_binary: &str,
        cwd: &str,
        port: u16,
    ) -> anyhow::Result<Box<dyn ChildHandle>>;
}

pub struct TokioSpawner;

#[async_trait]
impl Spawner for TokioSpawner {
    async fn spawn(
        &self,
        codex_binary: &str,
        cwd: &str,
        port: u16,
    ) -> anyhow::Result<Box<dyn ChildHandle>> {
        let child = spawn_codex_app_server(codex_binary, cwd, port).with_context(|| {
            format!("failed to spawn codex app-server (binary: {codex_binary}, cwd: {cwd})")
        })?;
        Ok(Box::new(TokioChildHandle { child }))
    }
}

fn spawn_codex_app_server(codex_binary: &str, cwd: &str, port: u16) -> anyhow::Result<tokio::process::Child> {
    let mut cmd = Command::new(codex_binary);
    cmd.arg("app-server")
        .arg("--listen")
        .arg(format!("ws://127.0.0.1:{port}"))
        .current_dir(cwd);
    match cmd.spawn() {
        Ok(child) => Ok(child),
        Err(primary_err) => {
            #[cfg(windows)]
            {
                if let Some(fallback) = windows_codex_fallback(codex_binary) {
                    let mut retry = Command::new(&fallback);
                    retry
                        .arg("app-server")
                        .arg("--listen")
                        .arg(format!("ws://127.0.0.1:{port}"))
                        .current_dir(cwd);
                    match retry.spawn() {
                        Ok(child) => return Ok(child),
                        Err(fallback_err) => {
                            return Err(anyhow::anyhow!(
                                "primary spawn error: {primary_err}; fallback `{}` error: {fallback_err}",
                                fallback.display()
                            ));
                        }
                    }
                }
            }
            Err(anyhow::Error::new(primary_err))
        }
    }
}

#[cfg(windows)]
fn windows_codex_fallback(codex_binary: &str) -> Option<PathBuf> {
    if !codex_binary.eq_ignore_ascii_case("codex") {
        return None;
    }
    let appdata = std::env::var("APPDATA").ok()?;
    let path = PathBuf::from(appdata).join("npm").join("codex.cmd");
    if path.exists() {
        Some(path)
    } else {
        None
    }
}

pub struct TokioChildHandle {
    child: tokio::process::Child,
}

#[async_trait]
impl ChildHandle for TokioChildHandle {
    async fn kill(&mut self) -> anyhow::Result<()> {
        self.child.start_kill()?;
        let _ = self.child.wait().await;
        Ok(())
    }

    fn pid(&self) -> u32 {
        self.child.id().unwrap_or_default()
    }
}

pub struct ProcessManager {
    codex_binary: String,
    port_start: u16,
    port_end: u16,
    processes: Mutex<HashMap<String, ProcessEntry>>,
    spawner: Arc<dyn Spawner>,
}

impl ProcessManager {
    pub fn new(codex_binary: String, port_start: u16, port_end: u16) -> Self {
        Self::new_with_spawner(codex_binary, port_start, port_end, Arc::new(TokioSpawner))
    }

    pub fn new_with_spawner(
        codex_binary: String,
        port_start: u16,
        port_end: u16,
        spawner: Arc<dyn Spawner>,
    ) -> Self {
        Self {
            codex_binary,
            port_start,
            port_end,
            processes: Mutex::new(HashMap::new()),
            spawner,
        }
    }

    pub async fn start(
        &self,
        instance: &InstanceRecord,
        configured_ports: &[u16],
    ) -> anyhow::Result<RunningInfo> {
        let mut guard = self.processes.lock().await;
        if let Some(existing) = guard.get(instance.id.as_str()) {
            return Ok(RunningInfo {
                pid: existing.child.pid(),
                port: existing.port,
                ws_url: format!("ws://127.0.0.1:{}", existing.port),
            });
        }

        let used_ports: HashSet<u16> = guard.values().map(|entry| entry.port).collect();
        let target_port = match instance.port.map(|v| v as u16) {
            Some(port) => {
                if used_ports.contains(&port) {
                    return Err(anyhow::anyhow!("port {port} already in use"));
                }
                port
            }
            None => pick_available_port(
                self.port_start,
                self.port_end,
                &used_ports,
                configured_ports,
            )
            .ok_or_else(|| anyhow::anyhow!("no available port in configured range"))?,
        };

        let child = self
            .spawner
            .spawn(&self.codex_binary, &instance.cwd, target_port)
            .await?;
        let pid = child.pid();

        guard.insert(
            instance.id.clone(),
            ProcessEntry {
                child,
                port: target_port,
            },
        );
        Ok(RunningInfo {
            pid,
            port: target_port,
            ws_url: format!("ws://127.0.0.1:{target_port}"),
        })
    }

    pub async fn stop(&self, instance_id: &str) -> anyhow::Result<()> {
        let mut guard = self.processes.lock().await;
        let mut process = guard
            .remove(instance_id)
            .ok_or_else(|| anyhow::anyhow!("instance is not running"))?;
        process.child.kill().await
    }

    pub async fn stop_all(&self) -> anyhow::Result<()> {
        let mut guard = self.processes.lock().await;
        let mut all = HashMap::new();
        std::mem::swap(&mut *guard, &mut all);
        drop(guard);

        let mut failures = Vec::new();
        for (instance_id, mut process) in all {
            if let Err(err) = process.child.kill().await {
                failures.push(format!("{instance_id}: {err:#}"));
            }
        }
        if failures.is_empty() {
            return Ok(());
        }
        Err(anyhow::anyhow!(
            "failed to stop some instances: {}",
            failures.join("; ")
        ))
    }

    pub async fn get_running_info(&self, instance_id: &str) -> Option<RunningInfo> {
        let guard = self.processes.lock().await;
        guard.get(instance_id).map(|entry| RunningInfo {
            pid: entry.child.pid(),
            port: entry.port,
            ws_url: format!("ws://127.0.0.1:{}", entry.port),
        })
    }
}

fn pick_available_port(
    start: u16,
    end: u16,
    running_ports: &HashSet<u16>,
    configured_ports: &[u16],
) -> Option<u16> {
    let mut blocked: HashSet<u16> = running_ports.iter().copied().collect();
    blocked.extend(configured_ports.iter().copied());
    (start..=end).find(|port| !blocked.contains(port))
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::sync::atomic::{AtomicU32, Ordering};

    struct MockChild {
        pid: u32,
        killed: bool,
    }

    #[async_trait]
    impl ChildHandle for MockChild {
        async fn kill(&mut self) -> anyhow::Result<()> {
            self.killed = true;
            Ok(())
        }

        fn pid(&self) -> u32 {
            self.pid
        }
    }

    struct MockSpawner {
        next_pid: AtomicU32,
    }

    #[async_trait]
    impl Spawner for MockSpawner {
        async fn spawn(
            &self,
            _codex_binary: &str,
            _cwd: &str,
            _port: u16,
        ) -> anyhow::Result<Box<dyn ChildHandle>> {
            let pid = self.next_pid.fetch_add(1, Ordering::SeqCst);
            Ok(Box::new(MockChild { pid, killed: false }))
        }
    }

    fn test_instance(id: &str, port: Option<i64>) -> InstanceRecord {
        InstanceRecord {
            id: id.to_string(),
            name: id.to_string(),
            port,
            cwd: ".".to_string(),
            auto_start: 0,
            active_conversation_id: None,
            created_at: "0".to_string(),
            updated_at: "0".to_string(),
        }
    }

    #[tokio::test]
    async fn allocates_free_port_when_not_configured() {
        let mgr = ProcessManager::new_with_spawner(
            "codex".to_string(),
            18081,
            18083,
            Arc::new(MockSpawner {
                next_pid: AtomicU32::new(1000),
            }),
        );
        let running = mgr
            .start(&test_instance("node-a", None), &[18081])
            .await
            .expect("start");
        assert_eq!(running.port, 18082);
    }

    #[tokio::test]
    async fn start_stop_lifecycle_works() {
        let mgr = ProcessManager::new_with_spawner(
            "codex".to_string(),
            18081,
            18083,
            Arc::new(MockSpawner {
                next_pid: AtomicU32::new(2000),
            }),
        );
        let running = mgr
            .start(&test_instance("node-a", Some(18081)), &[])
            .await
            .expect("start");
        assert_eq!(running.pid, 2000);
        assert!(mgr.get_running_info("node-a").await.is_some());
        mgr.stop("node-a").await.expect("stop");
        assert!(mgr.get_running_info("node-a").await.is_none());
    }

    #[tokio::test]
    async fn stop_all_stops_everything() {
        let mgr = ProcessManager::new_with_spawner(
            "codex".to_string(),
            18081,
            18083,
            Arc::new(MockSpawner {
                next_pid: AtomicU32::new(3000),
            }),
        );
        let _ = mgr
            .start(&test_instance("node-a", Some(18081)), &[])
            .await
            .expect("start node-a");
        let _ = mgr
            .start(&test_instance("node-b", Some(18082)), &[])
            .await
            .expect("start node-b");
        assert!(mgr.get_running_info("node-a").await.is_some());
        assert!(mgr.get_running_info("node-b").await.is_some());

        mgr.stop_all().await.expect("stop all");
        assert!(mgr.get_running_info("node-a").await.is_none());
        assert!(mgr.get_running_info("node-b").await.is_none());
    }
}
