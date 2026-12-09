//! The turn loop (§6.1) — the authoritative transcript is FORGE's, never the
//! DOM. Repair budget ≤2/turn → pause `model-format-drift`. Bridge failures
//! pause immediately with zero retries; 429 sleeps and retries ≤5. Paused is
//! resumable; the session log is append-only.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use serde_json::{json, Value};

use crate::engine::permissions::{self, Decision};
use crate::engine::local::{self as local_planner, LocalPlanner};
use crate::engine::provider::{self, Bridge, BridgeReply, ChatError, Parse};
use crate::engine::session::{Msg, PendingPermission, SessionCell, Status};
use crate::state::AppState;
use crate::tools::{self, ToolCtx};

const MAX_TURNS: u32 = 40;
const MAX_REPAIRS: u32 = 2;
const RATE_LIMIT_RETRIES: u32 = 5;
const COMPACT_THRESHOLD: usize = 24_000; // estimated tokens
const KEEP_RECENT: usize = 12;

pub const DEFAULT_REPAIR_PROMPT: &str = "Your previous reply did not contain exactly one fenced tool call block (tagged for FORGE) or a DONE: line. Reply again with exactly ONE fenced block and nothing else — no prose around it. Wait for RESULT before your next call.";

pub struct EngineDeps {
    pub bridge: Bridge,
    pub checkpoints_root: PathBuf,
    /// Refreshed from the bridge once it answers (background task);
    /// built-in wording until then — never blocks startup.
    pub repair_prompt: std::sync::RwLock<String>,
}

/// Bridge messages: FORGE's transcript → wire format (tool results become
/// ordinary user messages carrying the RESULT line, §4.4).
fn wire_messages(msgs: &[Msg]) -> Vec<Value> {
    msgs.iter()
        .map(|m| {
            json!({
                "role": if m.role == "tool" { "user" } else { m.role.as_str() },
                "content": m.content,
            })
        })
        .collect()
}

/// Which planner serves this turn: the LMArena bridge, or a detected local
/// OpenAI-compatible server when the bridge is unavailable (v1.0.6).
enum Planner {
    Bridge,
    Local(LocalPlanner),
}

pub async fn run_session(state: Arc<AppState>, cell: Arc<SessionCell>, deps: Arc<EngineDeps>) {
    let id = cell.data.read().await.id.clone();
    let mut call_n: u64 = cell.data.read().await.messages.iter().filter(|m| m.role == "tool").count() as u64;
    let mut repairs: u32 = 0;
    let mut turn: u32 = 0;
    let mut rate_retries: u32 = 0;
    let mut last_compact_turn: u32 = 0;

    loop {
        turn += 1;
        if turn > MAX_TURNS {
            pause(&cell, "turn budget exhausted").await;
            return;
        }

        // Cancel (Esc / pause button) checked between turns (§7.4 Esc → pause).
        let cancelled = cell.data.read().await.cancel;
        if cancelled {
            let mut s = cell.data.write().await;
            s.cancel = false;
            s.status = Status::Paused {
                reason: "paused by operator".into(),
            };
            s.pending = None;
            s.touch();
            cell.log_status(&s.status);
            cell.emit(json!({"type": "status", "status": s.status.clone()}));
            drop(s);
            return;
        }

        // The bridge must answer before we drive a turn. First launch can
        // take a while (the bridge materializes its browser bundle), so be
        // patient instead of failing blind. When it never comes up, fall back
        // to a detected LOCAL planner ("the local AI will do the local jobs");
        // only when neither exists do we pause — with the guardian's own
        // reason + bridge.log tail (auto-resumed when the bridge returns).
        let planner = match wait_for_bridge(&state, &deps).await {
            Ok(()) => {
                *state.planner.write().await = "bridge".to_string();
                Planner::Bridge
            }
            Err(e) => match local_planner::detect().await {
                Some(lp) => {
                    let label = format!("local:{} ({})", lp.base, lp.model);
                    state.ring.push(
                        "warn",
                        "engine",
                        format!("bridge unavailable ({e}) — local planner takes over: {label}"),
                    );
                    state.emit_global(json!({"type": "planner", "mode": "local", "base": lp.base, "model": lp.model}));
                    *state.planner.write().await = label;
                    Planner::Local(lp)
                }
                None => {
                    pause(
                        &cell,
                        &format!("bridge-down: {e}\nno local planner detected either — install Ollama (or any OpenAI-compatible server) for offline turns, or fix the bridge"),
                    )
                    .await;
                    return;
                }
            },
        };

        // Compaction pass (§6.1): one bridge call, same throttle, before chat.
        {
            let s = cell.data.read().await;
            let est = s.est_tokens() as usize;
            if est > COMPACT_THRESHOLD && s.messages.len() > KEEP_RECENT + 4 && turn.saturating_sub(last_compact_turn) > 3 {
                drop(s);
                match compact(&state, &cell, &deps, &planner).await {
                    Ok(()) => last_compact_turn = turn,
                    Err(ChatError::RateLimited { retry_after_secs }) => {
                        tokio::time::sleep(Duration::from_secs(retry_after_secs)).await;
                    }
                    Err(e) => {
                        pause_bridge(&state, &cell, &e).await;
                        return;
                    }
                }
            }
        }

        // One planner call (throttled by the bridge). Esc/pause during a
        // stream drops the connection — the partial stream is discarded (§7.4),
        // never spliced into the transcript.
        let (wire, workspace, conversation) = {
            let s = cell.data.read().await;
            (
                wire_messages(&s.messages),
                s.workspace.display().to_string(),
                s.id.clone(),
            )
        };
        let cell_emit = Arc::clone(&cell);
        let chat_fut = async {
            match &planner {
                Planner::Bridge => deps
                    .bridge
                    .chat(&conversation, &wire, &workspace, "chat", repairs, |d| {
                        cell_emit.emit(json!({"type": "delta", "text": d}));
                    })
                    .await,
                Planner::Local(lp) => {
                    let reply = lp.chat(&wire).await?;
                    // No streaming from a local server — surface the whole
                    // reply as one delta so the UI still shows the text.
                    cell_emit.emit(json!({"type": "delta", "text": reply.text}));
                    Ok(reply)
                }
            }
        };
        let chat_res = tokio::select! {
            r = chat_fut => Some(r),
            _ = cell.wake.notified() => None,
        };
        let reply: BridgeReply = match chat_res {
            None => {
                // Woken mid-call: only pause requests land here.
                let mut s = cell.data.write().await;
                if s.cancel {
                    s.cancel = false;
                    s.status = Status::Paused {
                        reason: "paused by operator (stream discarded)".into(),
                    };
                    s.pending = None;
                    s.touch();
                    cell.log_status(&s.status);
                    cell.emit(json!({"type": "status", "status": s.status.clone()}));
                    drop(s);
                    return;
                }
                continue; // spurious wake → re-issue the call
            }
            Some(Ok(r)) => r,
            Some(Err(ChatError::RateLimited { retry_after_secs })) => {
                rate_retries += 1;
                if rate_retries > RATE_LIMIT_RETRIES {
                    pause(&cell, "rate limited — bridge retries exhausted (§6.6)").await;
                    return;
                }
                tokio::time::sleep(Duration::from_secs(retry_after_secs.max(3))).await;
                turn -= 1; // same turn retried
                continue;
            }
            Some(Err(e)) => {
                // Selector failure / logged out / bridge down → pause immediately,
                // zero retries (§6.6).
                pause_bridge(&state, &cell, &e).await;
                return;
            }
        };
        rate_retries = 0;

        // Account usage (estimated from the bridge; never claimed as measured).
        {
            let mut s = cell.data.write().await;
            s.tokens_in += reply.input_est;
            s.tokens_out += reply.output_est;
            s.touch();
            cell.append_log(&json!({"type": "tokens", "in": s.tokens_in, "out": s.tokens_out}));
        }
        cell.emit(json!({"type": "tokens", "in": reply.input_est, "out": reply.output_est}));

        match reply.parse {
            Parse::Done => {
                if !reply.text.trim().is_empty() {
                    push(&cell, Msg::assistant(reply.text)).await;
                }
                finish(&cell, Status::Done).await;
                return;
            }
            Parse::Invalid { reason } => {
                repairs += 1;
                if !reply.text.trim().is_empty() {
                    push(&cell, Msg::assistant(reply.text)).await;
                }
                if repairs > MAX_REPAIRS {
                    pause(&cell, "model-format-drift — repair budget exhausted").await;
                    return;
                }
                let rp = deps
                    .repair_prompt
                    .read()
                    .unwrap_or_else(|e| e.into_inner())
                    .clone();
                let repair = format!("{rp}\n\n(reason: {reason})");
                push(&cell, Msg::user(repair)).await;
                continue;
            }
            Parse::Missing => {
                repairs += 1;
                if repairs > MAX_REPAIRS {
                    pause(&cell, "model-format-drift — no parseable block").await;
                    return;
                }
                let rp = deps
                    .repair_prompt
                    .read()
                    .unwrap_or_else(|e| e.into_inner())
                    .clone();
                push(&cell, Msg::user(rp)).await;
                continue;
            }
            Parse::Call { tool, input } => {
                repairs = 0;
                if !reply.text.trim().is_empty() {
                    push(&cell, Msg::assistant(reply.text)).await;
                }
                call_n += 1;
                let call_id = format!("c{call_n}");

                // Task (subagent) is engine-owned (§6.2 session/meta class).
                if tool == "Task" {
                    let result = run_subagent(&state, &cell, &input).await;
                    deliver(&cell, &call_id, "Task", result).await;
                    continue;
                }

                let validated = match tools::validate(&tool, &input) {
                    Ok(map) => map,
                    Err(e) => {
                        deliver(&cell, &call_id, &tool, Err(e)).await;
                        continue;
                    }
                };

                // Permission gate (§6.2) — prompts pause the loop, never fail open.
                let mode = cell.data.read().await.mode.clone();
                let always = cell.data.read().await.always_allow.clone();
                let decision = permissions::gate(&mode, &tool, &input, &always);
                let allowed = match decision {
                    Decision::Allow => true,
                    Decision::Denied { by } => {
                        deliver(&cell, &call_id, &tool, Err(format!("denied by {by}"))).await;
                        continue;
                    }
                    Decision::NeedPrompt => {
                        if !wait_permission(&cell, &call_id, &tool, &input).await {
                            // Operator paused/cancelled while the modal was open.
                            return;
                        }
                        let mut s = cell.data.write().await;
                        let d = s.decision.take().unwrap_or_else(|| "deny".into());
                        if d == "always" {
                            s.always_allow.insert(tool.clone());
                        }
                        let allowed_now = d == "allow-once" || d == "always";
                        s.status = Status::Running;
                        s.pending = None;
                        s.touch();
                        cell.log_status(&s.status);
                        cell.emit(json!({"type": "status", "status": s.status.clone()}));
                        allowed_now
                    }
                };
                if !allowed {
                    deliver(&cell, &call_id, &tool, Err("denied by operator".into())).await;
                    continue;
                }

                // Execute (§6.3/§6.4/§6.5 live inside the tools).
                cell.emit(json!({"type": "tool_start", "call_id": call_id, "tool": tool, "input": preview_input(&input)}));
                let t0 = std::time::Instant::now();
                let workspace = cell.data.read().await.workspace.clone();
                let session_id = cell.data.read().await.id.clone();
                let ctx = ToolCtx {
                    workspace,
                    checkpoints_root: deps.checkpoints_root.clone(),
                    session_id,
                    todos: Arc::clone(&cell.data.read().await.todos),
                };
                let res = tools::execute(&tool, &validated, &ctx).await;
                let ms = t0.elapsed().as_millis() as u64;
                cell.emit(json!({"type": "tool_end", "call_id": call_id, "tool": tool, "ok": res.ok, "ms": ms, "summary": res.summary}));
                let verdict = if res.ok { "ok" } else { "error" };
                let line = format!("RESULT {call_id} {tool} {verdict} — {}", res.summary);
                deliver_line(&cell, &call_id, &tool, line, res.ok).await;
            }
        }
    }
}

fn preview_input(input: &Value) -> Value {
    // Keep the event payload small: paths/commands only, no file bodies.
    let mut out = serde_json::Map::new();
    if let Some(o) = input.as_object() {
        for k in ["file_path", "notebook_path", "command", "pattern", "url", "query", "path", "description", "subagent", "glob"] {
            if let Some(v) = o.get(k) {
                out.insert(k.to_string(), v.clone());
            }
        }
        if let Some(arr) = o.get("edits") {
            out.insert("edits_count".into(), json!(arr.as_array().map(|a| a.len()).unwrap_or(0)));
        }
        if o.contains_key("new_source") {
            out.insert("new_source".into(), json!(true));
        }
        if o.contains_key("content") {
            out.insert("content_bytes".into(), json!(o["content"].as_str().map(|s| s.len()).unwrap_or(0)));
        }
    }
    Value::Object(out)
}

async fn push(cell: &Arc<SessionCell>, msg: Msg) {
    {
        let mut s = cell.data.write().await;
        s.messages.push(msg.clone());
        s.touch();
    }
    cell.log_msg(&msg);
    cell.emit(json!({"type": "message", "msg": msg}));
}

async fn deliver(cell: &Arc<SessionCell>, call_id: &str, tool: &str, result: Result<String, String>) {
    let (line, ok) = match result {
        Ok(s) => (format!("RESULT {call_id} {tool} ok — {s}"), true),
        Err(e) => (format!("RESULT {call_id} {tool} error — {e}"), false),
    };
    deliver_line(cell, call_id, tool, line, ok).await;
}

async fn deliver_line(cell: &Arc<SessionCell>, call_id: &str, tool: &str, line: String, ok: bool) {
    let msg = Msg::tool(call_id, tool, line);
    push(cell, msg).await;
    let _ = ok;
}

async fn finish(cell: &Arc<SessionCell>, status: Status) {
    let mut s = cell.data.write().await;
    s.status = status.clone();
    s.pending = None;
    s.touch();
    cell.log_status(&s.status);
    cell.emit(json!({"type": "status", "status": s.status.clone()}));
    cell.emit(json!({"type": "done"}));
}

async fn pause(cell: &Arc<SessionCell>, reason: &str) {
    let mut s = cell.data.write().await;
    s.status = Status::Paused {
        reason: reason.to_string(),
    };
    s.pending = None;
    s.touch();
    cell.log_status(&s.status);
    cell.emit(json!({"type": "status", "status": s.status.clone()}));
    cell.emit(json!({"type": "paused", "reason": reason}));
}

async fn pause_bridge(state: &AppState, cell: &Arc<SessionCell>, err: &ChatError) {
    let (code, message) = match err {
        ChatError::Down { code, message } => (code.clone(), message.clone()),
        ChatError::RateLimited { retry_after_secs } => (
            "rate-limited".to_string(),
            format!("retry after {retry_after_secs}s"),
        ),
    };
    let mut reason = format!("{code}: {message}");
    if code == "bridge-down" {
        // The raw socket error explains nothing — attach what the guardian
        // knows (spawn failures, restart budget) and the bridge's own output.
        let note = state.bridge.read().await.reason.clone();
        let tail = crate::state::bridge_log_tail(&state.config.data_dir, 500);
        reason = format!("{reason}\n guardian: {note}");
        if !tail.trim().is_empty() {
            reason = format!("{reason}\n bridge.log: {tail}");
        }
    }
    let emit_msg = reason.clone();
    cell.emit(json!({"type": "error", "code": code, "message": emit_msg}));
    pause(cell, &reason).await;
}

/// Wait for the bridge to answer /health (patient, bounded) — never a blind
/// instant failure on first launch, never an infinite hang.
async fn wait_for_bridge(state: &AppState, deps: &EngineDeps) -> Result<(), String> {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
    loop {
        if provider::health(deps.bridge.port).await.is_ok() {
            return Ok(());
        }
        {
            let b = state.bridge.read().await;
            if b.red {
                return Err(format!(
                    "bridge is red after {} restart(s): {}",
                    b.restarts, b.reason
                ));
            }
        }
        if tokio::time::Instant::now() >= deadline {
            let note = state.bridge.read().await.reason.clone();
            let tail = crate::state::bridge_log_tail(&state.config.data_dir, 500);
            let mut msg = format!("bridge not answering after 60s — last status: {note}");
            if !tail.trim().is_empty() {
                msg = format!("{msg}\n bridge.log: {tail}");
            }
            return Err(msg);
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
}

/// Returns true when a decision was recorded; false when cancelled/paused.
async fn wait_permission(
    cell: &Arc<SessionCell>,
    call_id: &str,
    tool: &str,
    input: &Value,
) -> bool {
    let preview = permissions::preview_for(tool, input);
    let class = tools::class_of(tool).to_string();
    {
        let mut s = cell.data.write().await;
        s.status = Status::WaitingPermission;
        s.decision = None;
        s.pending = Some(PendingPermission {
            call_id: call_id.to_string(),
            tool: tool.to_string(),
            input: input.clone(),
            preview,
            class: class.clone(),
        });
        s.touch();
        cell.log_status(&s.status);
        let status_event = s.status.clone();
        let preview_now = s.pending.as_ref().map(|p| p.preview.clone()).unwrap_or_default();
        cell.emit(json!({"type": "status", "status": status_event}));
        cell.emit(json!({
            "type": "permission",
            "call_id": call_id,
            "tool": tool,
            "class": class,
            "input": preview_input(input),
            "preview": preview_now,
        }));
    }
    loop {
        // Notify stores a permit even if the POST lands before we await (§9:
        // nothing is lost).
        cell.wake.notified().await;
        let mut s = cell.data.write().await;
        if s.cancel {
            s.cancel = false;
            s.status = Status::Paused {
                reason: "paused by operator (permission dismissed)".into(),
            };
            s.pending = None;
            s.touch();
            cell.log_status(&s.status);
            cell.emit(json!({"type": "status", "status": s.status.clone()}));
            return false;
        }
        if s.decision.is_some() {
            return true;
        }
    }
}

/// Compaction (§6.1): one bridge call; older messages collapse into a single
/// summary message; recent turns are kept verbatim.
async fn compact(
    state: &Arc<AppState>,
    cell: &Arc<SessionCell>,
    deps: &EngineDeps,
    planner: &Planner,
) -> Result<(), ChatError> {
    let (wire, workspace, conversation) = {
        let s = cell.data.read().await;
        (
            wire_messages(&s.messages),
            s.workspace.display().to_string(),
            s.id.clone(),
        )
    };
    let cell_emit = Arc::clone(cell);
    let reply = match planner {
        Planner::Bridge => {
            deps.bridge
                .chat(&conversation, &wire, &workspace, "compaction", 0, |d| {
                    cell_emit.emit(json!({"type": "delta", "text": d}));
                })
                .await?
        }
        Planner::Local(lp) => lp.chat(&wire).await?,
    };
    let summary = reply.text.trim();
    if summary.is_empty() {
        return Ok(());
    }
    let mut s = cell.data.write().await;
    let split_at = s.messages.len().saturating_sub(KEEP_RECENT);
    let keep: Vec<Msg> = s.messages.split_off(split_at);
    let mut new_front = vec![Msg::user(format!("[Conversation compacted — earlier turns summarized]\n{summary}"))];
    new_front.extend(keep);
    s.messages = new_front;
    s.touch();
    cell.append_log(&json!({"type": "compaction", "ts": crate::engine::session::now(), "tokens_est": s.est_tokens()}));
    cell.emit(json!({"type": "compacted", "tokens_est": s.est_tokens()}));
    let _ = state;
    Ok(())
}

/// Task tool (§6.2): spawn a linked child session — `explore` runs read-only
/// (plan mode), `general-purpose` inherits the parent's mode. The parent waits
/// for the child's final text; both sessions are fully visible in /sessions.
async fn run_subagent(state: &Arc<AppState>, cell: &Arc<SessionCell>, input: &Value) -> Result<String, String> {
    let description = input
        .get("description")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let subagent = input.get("subagent").and_then(|v| v.as_str()).unwrap_or("general-purpose");
    if description.trim().is_empty() {
        return Err("Task: description is required".into());
    }
    let (parent_id, workspace, parent_mode) = {
        let s = cell.data.read().await;
        (s.id.clone(), s.workspace.clone(), s.mode.clone())
    };
    let mode = if subagent == "explore" {
        "plan".to_string()
    } else {
        parent_mode
    };
    let (child_id, rx) = state
        .spawn_child(parent_id, description.clone(), workspace, mode)
        .await;
    cell.emit(json!({"type": "subagent_start", "child": child_id, "description": description}));
    let result = rx.await.map_err(|_| "subagent channel closed".to_string())?;
    cell.emit(json!({"type": "subagent_end", "child": child_id}));
    Ok(format!("subagent ({subagent}) finished:\n{result}"))
}
