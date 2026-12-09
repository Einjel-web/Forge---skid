//! Shared application state: sessions, bridge guardian (§2), diagnostics,
//! child-subagent bookkeeping.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::Serialize;
use serde_json::{json, Value};
use tokio::sync::{broadcast, oneshot, Mutex, RwLock};

use crate::config::Config;
use crate::diagnostics::Ring;
use crate::engine::provider;
use crate::engine::session::{load_from_log, Session, SessionCell, Status};
use crate::engine::turn::{self, EngineDeps};

#[derive(Clone, Debug, Serialize)]
pub struct BridgeStatus {
    pub managed: bool,
    pub url: String,
    pub pid: Option<u32>,
    pub restarts: u32,
    pub healthy: bool,
    pub last_ok: Option<u64>,
    pub red: bool,
    pub reason: String,
}

pub struct AppState {
    pub config: Config,
    pub sessions: RwLock<HashMap<String, Arc<SessionCell>>>,
    pub ring: Ring,
    pub bridge: RwLock<BridgeStatus>,
    pub deps: Arc<EngineDeps>,
    pub global_events: broadcast::Sender<Value>,
    pub child_results: Mutex<HashMap<String, oneshot::Sender<String>>>,
    /// Which planner served the last turn: "bridge" or "local:<base> (model)".
    pub planner: RwLock<String>,
    pub started: u64,
    pub shutting_down: std::sync::atomic::AtomicBool,
    child_seq: std::sync::atomic::AtomicU64,
    bridge_child: Mutex<Option<tokio::process::Child>>,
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
        let managed = !config.bridge_external;
        Self {
            planner: RwLock::new("bridge".to_string()),
            bridge: RwLock::new(BridgeStatus {
                managed,
                url: format!("http://127.0.0.1:{}", config.bridge_port),
                pid: None,
                restarts: 0,
                healthy: false,
                last_ok: None,
                red: false,
                reason: if managed {
                    "starting".into()
                } else {
                    "external (managed by operator)".into()
                },
            }),
            config,
            sessions: RwLock::new(HashMap::new()),
            ring: Ring::new(500),
            deps,
            global_events,
            child_results: Mutex::new(HashMap::new()),
            started: now(),
            shutting_down: std::sync::atomic::AtomicBool::new(false),
            child_seq: std::sync::atomic::AtomicU64::new(0),
            bridge_child: Mutex::new(None),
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
            if let Some(p) = parent {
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
            let s = cell.data.read().await;
            cell.append_log(&json!({
                "type": "init", "id": s.id, "title": s.title,
                "workspace": s.workspace.display().to_string(),
                "mode": s.mode, "created": s.created, "parent": s.parent,
            }));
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

    /// §6.6 shutdown: mark active sessions paused (resumable), kill the
    /// managed bridge, return once cleanup has run.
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
        // Kill the managed bridge child (graceful first, then hard).
        let child = self.bridge_child.lock().await.take();
        if let Some(mut c) = child {
            if let Some(pid) = c.id() {
                term_and_kill(pid);
            }
            let _ = c.start_kill();
        }
    }
}

/// SIGTERM → wait → SIGKILL for the bridge process (§6.5 discipline).
fn term_and_kill(pid: u32) {
    #[cfg(unix)]
    unsafe {
        libc::kill(pid as i32, libc::SIGTERM);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let _ = std::process::Command::new("taskkill")
            .args(["/PID", &pid.to_string()])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .creation_flags(0x0800_0000)
            .status();
    }
    #[cfg(not(any(unix, windows)))]
    let _ = pid;
}

// ---------------------------------------------------------------------------
// Bridge guardian (§2): spawn once, heartbeat every 10 s, backoff restarts,
// ≥3 consecutive failures → visible red status (never a silent dead loop).
// ---------------------------------------------------------------------------

pub fn start_bridge_guardian(state: Arc<AppState>) {
    tokio::spawn(async move {
        if !state.config.bridge_external {
            spawn_bridge(&state).await;
        }
        let mut interval = tokio::time::interval(Duration::from_secs(10));
        let mut failures: u32 = 0;
        let mut healthy_since: Option<Instant> = None;
        let mut last_probe = Instant::now();
        loop {
            interval.tick().await;
            if state.shutting_down.load(std::sync::atomic::Ordering::SeqCst) {
                return;
            }
            // Red stays VISIBLE but is never a dead end: every 60 s one probe
            // respawn, so a transient cause (port freed, AV relented) heals
            // itself; red clears only when health actually passes.
            {
                let (red, managed) = {
                    let st = state.bridge.read().await;
                    (st.red, st.managed)
                };
                if red && managed && last_probe.elapsed() >= Duration::from_secs(60) {
                    last_probe = Instant::now();
                    state.ring.push(
                        "warn",
                        "bridge",
                        "red — probe respawn attempt (self-heal)",
                    );
                    spawn_bridge(&state).await;
                }
            }
            let port = state.config.bridge_port;
            let health = provider::health(port).await;
            let mut status = state.bridge.write().await;
            match health {
                Ok(_) => {
                    let was_down = !status.healthy;
                    status.healthy = true;
                    status.last_ok = Some(now());
                    if status.red && status.managed {
                        status.red = false;
                        status.reason = "recovered".into();
                    } else if !status.red && status.reason == "starting" {
                        status.reason = "ok".into();
                    }
                    if !status.healthy {
                        status.reason = "ok".into();
                    }
                    failures = 0;
                    healthy_since.get_or_insert_with(Instant::now);
                    if healthy_since.map(|t| t.elapsed().as_secs() > 60).unwrap_or(false) {
                        status.restarts = 0; // stable for 60 s → reset budget
                        healthy_since = Some(Instant::now());
                    }
                    let should_resume = was_down && status.managed;
                    drop(status);
                    if should_resume {
                        // The bridge came back: sessions the engine paused with
                        // "bridge-down" resume themselves — no reinstall, no
                        // manual click (permission/model pauses are untouched).
                        state.ring.push(
                            "info",
                            "bridge",
                            "bridge healthy — auto-resuming sessions paused by bridge-down",
                        );
                        resume_bridge_paused(&state).await;
                    }
                }
                Err(e) => {
                    failures += 1;
                    status.healthy = false;
                    status.reason = format!("health check failed: {e}");
                    healthy_since = None;
                    if failures >= 3 {
                        drop(status);
                        state.ring.push("error", "bridge", format!("bridge unhealthy x{failures}: restarting"));
                        state.emit_global(json!({"type": "bridge", "state": "restarting", "failures": failures}));
                        if !state.config.bridge_external {
                            let red = restart_bridge(&state).await;
                            if red {
                                let mut status = state.bridge.write().await;
                                status.red = true;
                                status.reason =
                                    "bridge restart budget exhausted (≥3) — operator attention required".into();
                                state.ring.push("fatal", "bridge", status.reason.clone());
                                state.emit_global(json!({"type": "bridge", "state": "red", "reason": status.reason}));
                            }
                        }
                        failures = 0;
                    }
                }
            }
        }
    });
}

async fn spawn_bridge(state: &Arc<AppState>) {
    let cmd = &state.config.bridge_cmd;
    if cmd.is_empty() {
        let reason = if std::env::var("FORGE_BRIDGE_CMD").is_ok() {
            "FORGE_BRIDGE_CMD is set but empty — cannot start bridge".to_string()
        } else {
            "forge-bridge.exe not found in the install tree — incomplete install; run the setup exe again".to_string()
        };
        let mut status = state.bridge.write().await;
        status.red = true;
        status.reason = reason;
        state.ring.push("fatal", "bridge", status.reason.clone());
        state.emit_global(json!({"type": "bridge", "state": "red", "reason": status.reason.clone()}));
        return;
    }
    // Every bridge byte goes to data/bridge.log (§ nothing-is-silent): a
    // crash that kills the bridge must leave its reason on disk, and the
    // engine's pause message carries the tail of this file.
    let data = &state.config.data_dir;
    let _ = std::fs::create_dir_all(data);
    let log_path = data.join("bridge.log");
    let log_open = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&log_path);
    if let Ok(f) = &log_open {
        use std::io::Write;
        // `impl Write for &File`: a mutable binding of the shared handle.
        let mut f = f;
        let _ = writeln!(
            f,
            "\n=== bridge spawn ts={} cmd={} ===",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0),
            cmd.join(" ")
        );
    }
    let mut command = tokio::process::Command::new(&cmd[0]);
    command.args(&cmd[1..]);
    command.kill_on_drop(true);
    match log_open {
        Ok(f) => {
            let err_f = f.try_clone().ok();
            command.stdout(std::process::Stdio::from(f));
            if let Some(err_f) = err_f {
                command.stderr(std::process::Stdio::from(err_f));
            } else {
                command.stderr(std::process::Stdio::null());
            }
        }
        Err(e) => {
            state.ring.push(
                "warn",
                "bridge",
                format!("cannot open bridge.log ({e}) — bridge output discarded"),
            );
            command.stdout(std::process::Stdio::null());
            command.stderr(std::process::Stdio::null());
        }
    }
    // Windows: never flash a console window for the bridge (user-facing app).
    #[cfg(windows)]
    command.creation_flags(0x0800_0000);
    #[cfg(unix)]
    unsafe {
        command.pre_exec(|| {
            libc::setsid();
            Ok(())
        });
    }
    match command.spawn() {
        Ok(child) => {
            let pid = child.id();
            let mut slot = state.bridge_child.lock().await;
            *slot = Some(child);
            let mut status = state.bridge.write().await;
            status.pid = pid;
            status.reason = "started — waiting for first health".into();
            state
                .ring
                .push("info", "bridge", format!("bridge spawned pid={pid:?}"));
            state.emit_global(json!({"type": "bridge", "state": "started", "pid": pid}));
        }
        Err(e) => {
            if let Ok(mut f) = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(&state.config.data_dir.join("bridge.log"))
            {
                use std::io::Write;
                let _ = writeln!(f, "spawn failed: {e}");
            }
            let mut status = state.bridge.write().await;
            status.red = true;
            status.reason = format!("failed to spawn bridge ({}): {e}", cmd.join(" "));
            state.ring.push("fatal", "bridge", status.reason.clone());
            state.emit_global(json!({"type": "bridge", "state": "red", "reason": status.reason.clone()}));
        }
    }
}

/// Tail of data/bridge.log — surfaced in engine pause messages so a dead
/// bridge explains itself without anyone opening a file.
pub fn bridge_log_tail(data_dir: &std::path::Path, max_chars: usize) -> String {
    use std::io::{Read, Seek, SeekFrom};
    let path = data_dir.join("bridge.log");
    let mut f = match std::fs::File::open(&path) {
        Ok(f) => f,
        Err(_) => return String::new(),
    };
    let len = f.metadata().map(|m| m.len()).unwrap_or(0);
    let mut buf: Vec<u8> = Vec::new();
    if len > 8 * 1024 {
        let _ = f.seek(SeekFrom::End(-8 * 1024));
    }
    if f.read_to_end(&mut buf).is_err() {
        return String::new();
    }
    let text = String::from_utf8_lossy(&buf);
    let trimmed = text.trim();
    if trimmed.chars().count() <= max_chars {
        trimmed.to_string()
    } else {
        let skip = trimmed.chars().count() - max_chars;
        trimmed.chars().skip(skip).collect()
    }
}

/// Returns true if the restart budget is exhausted (status → red).
async fn restart_bridge(state: &Arc<AppState>) -> bool {
    // Reap the dead child first.
    {
        let mut slot = state.bridge_child.lock().await;
        if let Some(mut c) = slot.take() {
            let _ = c.start_kill();
            let _ = c.wait().await;
        }
    }
    let restarts = {
        let mut status = state.bridge.write().await;
        status.restarts += 1;
        status.restarts
    };
    if restarts > 3 {
        return true;
    }
    let backoff = match restarts {
        1 => 1,
        2 => 2,
        _ => 5,
    };
    state
        .ring
        .push("warn", "bridge", format!("bridge restart #{restarts} after {backoff}s backoff"));
    tokio::time::sleep(Duration::from_secs(backoff)).await;
    spawn_bridge(state).await;
    false
}

/// Auto-resume exactly the sessions the engine paused because the bridge was
/// down (reason prefix `bridge-down`). Permission pauses, model pauses and
/// operator pauses are never touched.
async fn resume_bridge_paused(state: &Arc<AppState>) {
    let cells: Vec<Arc<SessionCell>> =
        state.sessions.read().await.values().cloned().collect();
    for cell in cells {
        {
            let mut s = cell.data.write().await;
            match &s.status {
                Status::Paused { reason } if reason.starts_with("bridge-down") => {
                    s.status = Status::Running;
                    s.cancel = false;
                    s.touch();
                    cell.log_status(&s.status);
                    cell.emit(json!({"type": "status", "status": s.status.clone()}));
                }
                _ => continue,
            }
        }
        // engine_alive guards double-starts (user may have clicked resume first).
        let _ = state.start_engine(Arc::clone(&cell));
    }
}
