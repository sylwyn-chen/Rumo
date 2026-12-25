pub mod protocol;
pub mod server;
pub mod tools;

use std::collections::HashMap;
use std::sync::{Arc, RwLock};
use std::time::Duration;

use anyhow::Result;
use tokio::runtime::Handle;
use tokio::sync::{oneshot, watch, Mutex as AsyncMutex, RwLock as AsyncRwLock};
use tokio::task::JoinHandle;

use crate::config::{
    ConnectionProfile, ExecutionLogEntry, McpConnectionScope,
};
use crate::mongo::{connect, MongoSession};

pub type McpLogSink = Arc<dyn Fn(ExecutionLogEntry) + Send + Sync>;

#[derive(Clone, Default)]
pub struct McpRuntimeSnapshot {
    pub scopes: Vec<McpConnectionScope>,
    pub profiles: Vec<ConnectionProfile>,
    pub session_passwords: HashMap<String, String>,
}

impl McpRuntimeSnapshot {
    pub fn any_write_enabled(&self) -> bool {
        self.profiles.iter().any(|p| {
            self.scopes
                .iter()
                .any(|s| s.connection_id == p.id && s.allows_write())
        })
    }
}

#[derive(Default)]
struct SessionRegistry {
    generations: HashMap<String, u64>,
    sessions: HashMap<String, MongoSession>,
    connect_locks: HashMap<String, Arc<AsyncMutex<()>>>,
}

pub struct McpSharedState {
    snapshot: RwLock<Arc<McpRuntimeSnapshot>>,
    registry: AsyncRwLock<SessionRegistry>,
    log_sink: McpLogSink,
}

impl McpSharedState {
    pub fn new(snapshot: McpRuntimeSnapshot, log_sink: McpLogSink) -> Self {
        Self {
            snapshot: RwLock::new(Arc::new(snapshot)),
            registry: AsyncRwLock::new(SessionRegistry::default()),
            log_sink,
        }
    }

    pub fn snapshot(&self) -> Arc<McpRuntimeSnapshot> {
        let guard = self
            .snapshot
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        Arc::clone(&guard)
    }

    pub fn update_snapshot(&self, snapshot: McpRuntimeSnapshot) {
        let mut guard = self
            .snapshot
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *guard = Arc::new(snapshot);
    }

    pub async fn upsert_session(&self, session: MongoSession) {
        let mut reg = self.registry.write().await;
        reg.sessions.insert(session.connection_id.clone(), session);
    }

    pub async fn invalidate_session(&self, connection_id: &str) {
        let mut reg = self.registry.write().await;
        let gen = reg
            .generations
            .entry(connection_id.to_string())
            .or_insert(0);
        *gen = gen.wrapping_add(1);
        reg.sessions.remove(connection_id);
    }

    pub async fn clear_sessions(&self) {
        let mut reg = self.registry.write().await;
        let keys: Vec<String> = reg
            .sessions
            .keys()
            .chain(reg.generations.keys())
            .cloned()
            .collect();
        for k in keys {
            let gen = reg.generations.entry(k).or_insert(0);
            *gen = gen.wrapping_add(1);
        }
        reg.sessions.clear();
        reg.connect_locks.clear();
    }

    pub async fn has_session(&self, connection_id: &str) -> bool {
        let reg = self.registry.read().await;
        reg.sessions.contains_key(connection_id)
    }

    pub async fn get_or_connect_session(
        &self,
        profile: &ConnectionProfile,
        session_password: Option<&str>,
    ) -> Result<MongoSession> {
        {
            let reg = self.registry.read().await;
            if let Some(existing) = reg.sessions.get(&profile.id) {
                return Ok(existing.clone());
            }
        }

        if profile.needs_password_prompt(session_password) {
            anyhow::bail!(
                "连接「{}」未保存密码，请先在 Rumo 中连接该实例（或开启「记住密码」）后再通过 MCP 访问",
                profile.name
            );
        }

        let conn_lock = {
            let mut reg = self.registry.write().await;
            Arc::clone(
                reg.connect_locks
                    .entry(profile.id.clone())
                    .or_insert_with(|| Arc::new(AsyncMutex::new(()))),
            )
        };
        let _guard = conn_lock.lock().await;

        let gen_before = {
            let reg = self.registry.read().await;
            if let Some(existing) = reg.sessions.get(&profile.id) {
                return Ok(existing.clone());
            }
            reg.generations.get(&profile.id).copied().unwrap_or(0)
        };

        let session = connect(profile, session_password).await?;

        let mut reg = self.registry.write().await;
        let gen_after = reg.generations.get(&profile.id).copied().unwrap_or(0);
        if gen_after == gen_before {
            reg.sessions.insert(profile.id.clone(), session.clone());
        }
        Ok(session)
    }

    pub fn emit_log(&self, entry: ExecutionLogEntry) {
        (self.log_sink)(entry);
    }
}

pub struct McpServerHandle {
    pub port: u16,
    shutdown_tx: Option<watch::Sender<bool>>,
    done_rx: Option<oneshot::Receiver<()>>,
    join_handle: Option<JoinHandle<()>>,
    rt_handle: Handle,
}

impl McpServerHandle {
    pub fn endpoint_url(&self) -> String {
        format!("http://127.0.0.1:{}/mcp", self.port)
    }

    pub fn stop(&mut self) {
        if let Some(tx) = self.shutdown_tx.take() {
            let _ = tx.send(true);
        }
        if let Some(done_rx) = self.done_rx.take() {
            if Handle::try_current().is_err() {
                self.rt_handle.block_on(async {
                    let _ = tokio::time::timeout(Duration::from_millis(500), done_rx).await;
                });
            }
        }
        if let Some(handle) = self.join_handle.take() {
            handle.abort();
        }
    }
}

impl Drop for McpServerHandle {
    fn drop(&mut self) {
        self.stop();
    }
}

pub fn start_local_server(
    rt: &Handle,
    port: u16,
    state: Arc<McpSharedState>,
) -> Result<McpServerHandle> {
    let bind_addr = format!("127.0.0.1:{port}");
    let listener = rt.block_on(async { tokio::net::TcpListener::bind(&bind_addr).await })?;
    let actual_port = listener.local_addr()?.port();
    let (shutdown_tx, shutdown_rx) = watch::channel(false);
    let (done_tx, done_rx) = oneshot::channel();

    tracing::info!(
        endpoint = %format!("http://127.0.0.1:{actual_port}/mcp"),
        "Rumo local MCP server started"
    );

    let join_handle = rt.spawn(async move {
        server::serve(listener, state, shutdown_rx).await;
        let _ = done_tx.send(());
        tracing::info!(port = actual_port, "Rumo local MCP server stopped");
    });

    Ok(McpServerHandle {
        port: actual_port,
        shutdown_tx: Some(shutdown_tx),
        done_rx: Some(done_rx),
        join_handle: Some(join_handle),
        rt_handle: rt.clone(),
    })
}

pub fn build_client_config_json_for_port(port: u16) -> String {
    let url = format!("http://127.0.0.1:{port}/mcp");
    serde_json::to_string_pretty(&serde_json::json!({
        "mcpServers": {
            "rumo": {
                "url": url
            }
        }
    }))
    .unwrap_or_else(|_| format!("{{\"mcpServers\":{{\"rumo\":{{\"url\":\"{url}\"}}}}}}"))
}
