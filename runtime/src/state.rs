//! Shared application state: sessions, model providers, diagnostics,
//! child-subagent bookkeeping.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};
use tokio::sync::{broadcast, oneshot, Mutex, RwLock};

use crate::config::Config;
use crate::diagnostics::Ring;
use crate::engine::session::{load_from_log, Session, SessionCell, Status};
use crate::engine::turn::{self, EngineDeps};

pub struct AppState {
    pub config: Config,
    pub sessions: RwLock<HashMap<String, Arc<SessionCell>>>,
    pub ring: Ring,
    pub deps: Arc<EngineDeps>,
    pub global_events: broadcast::Sender<Value>,
    pub child_results: Mutex<HashMap<String, oneshot::Sender<String>>>,
    /// "provider · model" that served the most recent turn (shown in the UI).
    pub last_provider: RwLock<String>,
    pub started: u64,
    pub shutting_down: std::sync::atomic::AtomicBool,
    child_seq: std::sync::atomic::AtomicU64,
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

impl AppState {
    pub fn new(config: Config, deps: Arc<EngineDeps>) -> Self {
        let (global_events, _) = broadcast::channel(256);
        Self {
            last_provider: RwLock::new(String::new()),
            config,
            sessions: RwLock::new(HashMap::new()),
            ring: Ring::new(500),
            deps,
            global_events,
            child_results: Mutex::new(HashMap::new()),
            started: now(),
            shutting_down: std::sync::atomic::AtomicBool::new(false),
            child_seq: std::sync::atomic::AtomicU64::new(0),
        }
    }

    pub fn emit_global(&self, event: Value) {
        let _ = self.global_events.send(event);
    }

    /// Register a session cell (created by POST /sessions or spawn_child).
    pub async fn register(&self, cell: Arc<SessionCell>) {
        let id = cell.data.read().await.id.clone();
        self.sessions.write().await.insert(id.clone(), cell);
        self.emit_global(json!({"type": "session.created", "id": id}));
    }

    pub async fn get(&self, id: &str) -> Option<Arc<SessionCell>> {
        self.sessions.read().await.get(id).cloned()
    }

    /// Load a previously saved session from disk (resume / session list).
    pub async fn load_from_disk(&self, id: &str) -> Option<Arc<SessionCell>> {
        if let Some(c) = self.get(id).await {
            return Some(c);
        }
        let path = self.config.sessions_dir().join(format!("{id}.jsonl"));
        let (session, events) = load_from_log(&path)?;
        let cell = self.cell_from_session(session, &path).await;
        for e in events {
            cell.emit(e);
        }
        Some(cell)
    }

    async fn cell_from_session(&self, session: Session, path: &PathBuf) -> Arc<SessionCell> {
        let (tx, _) = broadcast::channel(1024);
        let cell = Arc::new(SessionCell {
            data: RwLock::new(session),
            events: tx,
            wake: tokio::sync::Notify::new(),
            log_path: path.clone(),
            engine_alive: std::sync::atomic::AtomicBool::new(false),
        });
        self.sessions.write().await.insert(cell.data.read().await.id.clone(), Arc::clone(&cell));
        cell
    }

    pub async fn create_session(&self, title: &str, workspace: Option<PathBuf>, mode: &str) -> Arc<SessionCell> {
        let seq = self.child_seq.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let id = format!("s{}-{}", now(), seq);
        let ws = workspace.unwrap_or_else(|| self.config.workspace.clone());
        let session = Session::new(id.clone(), title.to_string(), ws, mode.to_string(), None);
        let path = self.config.sessions_dir().join(format!("{id}.jsonl"));
        let cell = self.cell_from_session(session, &path).await;
        // init line for resume (§6.6)
        {
            let s = cell.data.read().await;
            cell.append_log(&json!({
                "type": "init",
                "id": s.id, "title": s.title,
                "workspace": s.workspace.display().to_string(),
                "mode": s.mode, "created": s.created, "parent": s.parent,
            }));
        }
        self.emit_global(json!({"type": "session.created", "id": id}));
        cell
    }

    /// Spawn the turn loop for a session (used by create + resume + continue).
    /// Refuses when a loop is already alive for the session (single engine).
    pub fn start_engine(self: &Arc<Self>, cell: Arc<SessionCell>) -> bool {
        if cell
            .engine_alive
            .swap(true, std::sync::atomic::Ordering::SeqCst)
        {
            return false;
        }
        let state = Arc::clone(self);
        let deps = Arc::clone(&self.deps);
        tokio::spawn(async move {
            let id = cell.data.read().await.id.clone();
            turn::run_session(Arc::clone(&state), Arc::clone(&cell), deps).await;
            cell.engine_alive
                .store(false, std::sync::atomic::Ordering::SeqCst);
            // Any terminal transition → notify + persist final status.
            let (final_text, parent) = {
                let s = cell.data.read().await;
                let last = s
                    .messages
                    .iter()
                    .rev()
                    .find(|m| m.role == "assistant")
                    .map(|m| m.content.clone())
                    .unwrap_or_default();
                (last, s.parent.clone())
            };
            if let Some(_p) = parent {
                state.complete_child(&id, final_text).await;
            }
            state.emit_global(json!({"type": "session.status", "id": id}));
        });
        true
    }

    /// Task tool: create a linked child session and wait for its result.
    pub async fn spawn_child(
        self: &Arc<Self>,
        parent: String,
        description: String,
        workspace: PathBuf,
        mode: String,
    ) -> (String, oneshot::Receiver<String>) {
        let seq = self.child_seq.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let id = format!("{parent}-sub{seq}");
        let session = Session::new(id.clone(), description.clone(), workspace, mode, Some(parent.clone()));
        let path = self.config.sessions_dir().join(format!("{id}.jsonl"));
        let cell = self.cell_from_session(session, &path).await;
        {
            let mut s = cell.data.write().await;
            cell.append_log(&json!({
                "type": "init", "id": s.id, "title": s.title,
                "workspace": s.workspace.display().to_string(),
                "mode": s.mode, "created": s.created, "parent": s.parent,
            }));
            // The subagent's task is its first user message.
            let msg = crate::engine::session::Msg::user(description.clone());
            s.messages.push(msg.clone());
            cell.log_msg(&msg);
        }
        let (tx, rx) = oneshot::channel();
        self.child_results.lock().await.insert(id.clone(), tx);
        self.emit_global(json!({"type": "session.created", "id": id, "parent": parent}));
        self.start_engine(cell);
        (id, rx)
    }

    async fn complete_child(&self, child_id: &str, text: String) {
        if let Some(tx) = self.child_results.lock().await.remove(child_id) {
            let _ = tx.send(text);
        }
    }

    /// Shutdown: mark active sessions paused (resumable).
    pub async fn shutdown(&self) {
        self.shutting_down
            .store(true, std::sync::atomic::Ordering::SeqCst);
        for (id, cell) in self.sessions.read().await.clone() {
            let mut s = cell.data.write().await;
            if matches!(s.status, Status::Running | Status::WaitingPermission) {
                s.status = Status::Paused {
                    reason: "runtime shutting down — resume after restart".into(),
                };
                s.cancel = true;
                s.pending = None;
                s.touch();
                cell.log_status(&s.status);
                cell.emit(json!({"type": "status", "status": s.status.clone()}));
                let _ = id;
            }
        }
    }
}
