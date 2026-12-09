//! Session state + append-only session.jsonl (§6.1, §6.6). Crash-safe by
//! construction: every message and status transition is appended before the
//! next step; resume rebuilds from the log.

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::sync::{broadcast, Notify, RwLock};

use crate::tools::Todo;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Msg {
    pub role: String, // user | assistant | tool
    pub content: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tool: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub call_id: Option<String>,
    /// Native tool calls the model made in this assistant turn (OpenAI
    /// `tool_calls` shape). Absent on user/tool messages and on sessions
    /// written before native tool calling.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_calls: Option<Vec<ToolCallRec>>,
}

/// One tool call as the model issued it: `arguments` is the JSON object.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct ToolCallRec {
    pub id: String,
    pub name: String,
    pub arguments: Value,
}

impl Msg {
    pub fn user(content: impl Into<String>) -> Self {
        Self {
            role: "user".into(),
            content: content.into(),
            tool: None,
            call_id: None,
            tool_calls: None,
        }
    }
    pub fn assistant(content: impl Into<String>) -> Self {
        Self {
            role: "assistant".into(),
            content: content.into(),
            tool: None,
            call_id: None,
            tool_calls: None,
        }
    }
    pub fn assistant_calls(content: impl Into<String>, calls: Vec<ToolCallRec>) -> Self {
        Self {
            role: "assistant".into(),
            content: content.into(),
            tool: None,
            call_id: None,
            tool_calls: if calls.is_empty() { None } else { Some(calls) },
        }
    }
    pub fn tool(call_id: impl Into<String>, tool: impl Into<String>, content: impl Into<String>) -> Self {
        Self {
            role: "tool".into(),
            content: content.into(),
            tool: Some(tool.into()),
            call_id: Some(call_id.into()),
            tool_calls: None,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum Status {
    Running,
    WaitingPermission,
    Paused { reason: String },
    Done,
    Failed { reason: String },
}

#[derive(Clone, Debug, Serialize)]
pub struct PendingPermission {
    pub call_id: String,
    pub tool: String,
    pub input: Value,
    pub preview: String,
    pub class: String,
}

pub struct Session {
    pub id: String,
    pub title: String,
    pub workspace: PathBuf,
    pub mode: String, // default | acceptEdits | plan | bypassPermissions
    pub messages: Vec<Msg>,
    pub status: Status,
    pub always_allow: HashSet<String>,
    pub todos: Arc<RwLock<Vec<Todo>>>,
    pub pending: Option<PendingPermission>,
    pub decision: Option<String>, // allow-once | always | deny
    pub cancel: bool,             // Esc / pause requested
    pub tokens_in: u64,           // estimated (chars/4) — never claimed as measured
    pub tokens_out: u64,
    pub created: u64,
    pub updated: u64,
    pub parent: Option<String>,
}

pub fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

impl Session {
    pub fn new(id: String, title: String, workspace: PathBuf, mode: String, parent: Option<String>) -> Self {
        let ts = now();
        Self {
            id,
            title,
            workspace,
            mode,
            messages: Vec::new(),
            status: Status::Running,
            always_allow: HashSet::new(),
            todos: Arc::new(RwLock::new(Vec::new())),
            pending: None,
            decision: None,
            cancel: false,
            tokens_in: 0,
            tokens_out: 0,
            created: ts,
            updated: ts,
            parent,
        }
    }

    pub fn est_tokens(&self) -> u64 {
        self.messages
            .iter()
            .map(|m| (m.content.len() as u64 + 3) / 4)
            .sum()
    }

    pub fn touch(&mut self) {
        self.updated = now();
    }
}

/// The per-session cell shared between the engine task and HTTP routes.
pub struct SessionCell {
    pub data: RwLock<Session>,
    pub events: broadcast::Sender<Value>,
    pub wake: Notify,
    pub log_path: PathBuf,
    /// Single-engine guard: start_engine refuses when a loop is alive (§6.1
    /// one turn loop per session).
    pub engine_alive: std::sync::atomic::AtomicBool,
}

impl SessionCell {
    pub fn emit(&self, event: Value) {
        let _ = self.events.send(event);
    }

    /// Append one line to session.jsonl (§6.6 crash-safe log).
    pub fn append_log(&self, entry: &Value) {
        use std::io::Write;
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&self.log_path) {
            let _ = writeln!(f, "{entry}");
        }
    }

    pub fn log_msg(&self, msg: &Msg) {
        self.append_log(&serde_json::json!({"type": "msg", "ts": now(), "msg": msg}));
    }

    pub fn log_status(&self, status: &Status) {
        self.append_log(&serde_json::json!({"type": "status", "ts": now(), "status": status}));
    }
}

/// Rebuild a session from its jsonl (resume). Returns (Session, events replay).
pub fn load_from_log(path: &PathBuf) -> Option<(Session, Vec<Value>)> {
    let text = std::fs::read_to_string(path).ok()?;
    let mut session: Option<Session> = None;
    let mut events = Vec::new();
    for line in text.lines() {
        let Ok(v) = serde_json::from_str::<Value>(line) else { continue };
        match v.get("type").and_then(|t| t.as_str()) {
            Some("init") => {
                session = Some(Session {
                    id: v["id"].as_str().unwrap_or("").to_string(),
                    title: v["title"].as_str().unwrap_or("").to_string(),
                    workspace: PathBuf::from(v["workspace"].as_str().unwrap_or(".")),
                    mode: v["mode"].as_str().unwrap_or("default").to_string(),
                    messages: Vec::new(),
                    status: Status::Paused { reason: "resumed".into() },
                    always_allow: HashSet::new(),
                    todos: Arc::new(RwLock::new(Vec::new())),
                    pending: None,
                    decision: None,
                    cancel: false,
                    tokens_in: 0,
                    tokens_out: 0,
                    created: v["created"].as_u64().unwrap_or(0),
                    updated: now(),
                    parent: v.get("parent").and_then(|p| p.as_str()).map(str::to_string),
                });
            }
            Some("msg") => {
                if let Some(s) = session.as_mut() {
                    if let Ok(msg) = serde_json::from_value::<Msg>(v["msg"].clone()) {
                        s.messages.push(msg);
                    }
                }
            }
            Some("tokens") => {
                if let Some(s) = session.as_mut() {
                    s.tokens_in = v["in"].as_u64().unwrap_or(s.tokens_in);
                    s.tokens_out = v["out"].as_u64().unwrap_or(s.tokens_out);
                }
            }
            Some("status") => {
                if let Some(s) = session.as_mut() {
                    if let Ok(st) = serde_json::from_value::<Status>(v["status"].clone()) {
                        s.status = st.clone();
                        events.push(serde_json::json!({"type": "status", "status": st}));
                    }
                }
            }
            _ => {}
        }
    }
    session.map(|s| (s, events))
}
