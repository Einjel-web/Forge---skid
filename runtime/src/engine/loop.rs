//! The turn loop. The authoritative transcript is FORGE's session log. Each
//! turn asks the provider chain (`llm.rs`) for the next step, executes the
//! returned tool calls through the permission gate, and feeds the results
//! back. A reply without tool calls is the final answer. Malformed calls get
//! a repair prompt (budget 2 per turn → pause). Rate limits sleep and retry;
//! provider outages pause the session with the reason. Paused is resumable.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use serde_json::{json, Value};

use crate::engine::llm::{Call, ChatError, Llm, Reply};
use crate::engine::permissions::{self, Decision};
use crate::engine::session::{Msg, PendingPermission, SessionCell, Status, ToolCallRec};
use crate::state::AppState;
use crate::tools::{self, ToolCtx};

const MAX_TURNS: u32 = 60;
const MAX_REPAIRS: u32 = 2;
const RATE_LIMIT_RETRIES: u32 = 6;
const COMPACT_THRESHOLD: usize = 60_000; // estimated tokens
const KEEP_RECENT: usize = 12;

pub const REPAIR_PROMPT: &str = "Your previous reply tried to call a tool but the call could not be read. \
Call the tool again with valid arguments (one call per tool-call block), or, if the task is finished, reply with your final answer and no tool call.";

pub const COMPACTION_INSTRUCTION: &str = "Summarize the conversation so far so the work can continue from the summary alone: \
the task goal, decisions made, files touched (with paths), what remains to do, and any errors still open. Be concise and complete. Plain text only.";

pub struct EngineDeps {
    pub llm: Arc<Llm>,
    pub checkpoints_root: PathBuf,
}

/// System prompt for every turn.
pub fn system_prompt(workspace: &str) -> String {
    let os = if cfg!(windows) { "Windows (commands run in cmd.exe)" } else { "a Unix-like OS (commands run in sh)" };
    format!(
        "You are FORGE, a coding agent running on the user's computer. You work by calling tools that read and \
change files and run commands in the workspace, then you continue from their results.\n\n\
Workspace: {workspace}\nOperating system: {os}\n\n\
Rules:\n\
- Read the relevant files before editing them. Edits must match the existing text exactly once.\n\
- Prefer small, verifiable steps. After changing code, run the project's tests or build when they exist.\n\
- If a tool result is an error, adapt; never repeat a failing call unchanged.\n\
- Some calls need the user's approval; a denial is a decision, not an error to retry around.\n\
- Paths are relative to the workspace unless absolute. Do not touch files outside it.\n\
- When the task is complete, reply with a short summary of what you did and how you verified it, with no tool call."
    )
}

pub async fn run_session(state: Arc<AppState>, cell: Arc<SessionCell>, deps: Arc<EngineDeps>) {
    let mut repairs: u32 = 0;
    let mut turn: u32 = 0;
    let mut rate_retries: u32 = 0;
    let mut last_compact_turn: u32 = 0;

    loop {
        turn += 1;
        if turn > MAX_TURNS {
            pause(&cell, "turn budget exhausted — resume to continue").await;
            return;
        }
        if take_cancel(&cell, "paused by operator").await {
            return;
        }

        // Compaction: long transcripts are summarized before the next turn.
        {
            let s = cell.data.read().await;
            let est = s.est_tokens() as usize;
            let due = est > COMPACT_THRESHOLD
                && s.messages.len() > KEEP_RECENT + 4
                && turn.saturating_sub(last_compact_turn) > 3;
            drop(s);
            if due {
                match compact(&cell, &deps).await {
                    Ok(()) => last_compact_turn = turn,
                    Err(e) => state.ring.push("warn", "engine", format!("compaction skipped: {e}")),
                }
            }
        }

        let (msgs, workspace) = {
            let s = cell.data.read().await;
            (s.messages.clone(), s.workspace.display().to_string())
        };
        let system = system_prompt(&workspace);
        let chat_fut = deps.llm.chat(&system, &msgs, true);
        let chat_res = tokio::select! {
            r = chat_fut => Some(r),
            _ = cell.wake.notified() => None,
        };
        let reply: Reply = match chat_res {
            None => {
                // Woken mid-call: a pause request (the reply is discarded).
                if take_cancel(&cell, "paused by operator (reply discarded)").await {
                    return;
                }
                turn -= 1;
                continue;
            }
            Some(Ok(r)) => r,
            Some(Err(ChatError::RateLimited { retry_after_secs, detail })) => {
                rate_retries += 1;
                if rate_retries > RATE_LIMIT_RETRIES {
                    pause(
                        &cell,
                        &format!(
                            "rate-limited: every configured provider is at its limit ({detail}). Resume later, \
                             or add another provider in Settings."
                        ),
                    )
                    .await;
                    return;
                }
                let wait = retry_after_secs.clamp(3, 90);
                cell.emit(json!({"type": "rate_limited", "retry_in_secs": wait, "detail": detail}));
                state.ring.push("warn", "provider", format!("rate limited, retrying in {wait}s: {detail}"));
                // Sleep, but wake immediately on pause.
                tokio::select! {
                    _ = tokio::time::sleep(Duration::from_secs(wait)) => {}
                    _ = cell.wake.notified() => {}
                }
                turn -= 1;
                continue;
            }
            Some(Err(ChatError::Down { code, message })) => {
                state.ring.push("error", "provider", format!("{code}: {message}"));
                cell.emit(json!({"type": "error", "code": code, "message": message}));
                pause(&cell, &format!("{code}: {message}")).await;
                return;
            }
        };
        rate_retries = 0;

        // Which provider answered — always visible, fallbacks included.
        let label = format!("{} · {}", reply.provider, reply.model);
        *state.last_provider.write().await = label.clone();
        cell.emit(json!({
            "type": "provider",
            "provider": reply.provider,
            "model": reply.model,
            "fallback_from": reply.fallback_from,
        }));
        if !reply.fallback_from.is_empty() {
            state.ring.push(
                "warn",
                "provider",
                format!("served by {label} after: {}", reply.fallback_from.join(" | ")),
            );
        }

        {
            let mut s = cell.data.write().await;
            s.tokens_in += reply.input_tokens;
            s.tokens_out += reply.output_tokens;
            s.touch();
            cell.append_log(&json!({"type": "tokens", "in": s.tokens_in, "out": s.tokens_out}));
        }
        cell.emit(json!({"type": "tokens", "in": reply.input_tokens, "out": reply.output_tokens}));

        if let Some(reason) = reply.invalid.clone() {
            repairs += 1;
            if !reply.text.trim().is_empty() {
                push(&cell, Msg::assistant(reply.text.clone())).await;
            }
            if repairs > MAX_REPAIRS {
                pause(&cell, &format!("model-format-drift — the model kept sending unreadable tool calls ({reason})")).await;
                return;
            }
            push(&cell, Msg::user(format!("{REPAIR_PROMPT}\n\n(reason: {reason})"))).await;
            continue;
        }

        if reply.calls.is_empty() {
            if !reply.text.trim().is_empty() {
                push(&cell, Msg::assistant(reply.text)).await;
            }
            finish(&cell, Status::Done).await;
            return;
        }

        repairs = 0;
        let recs: Vec<ToolCallRec> = reply
            .calls
            .iter()
            .map(|c| ToolCallRec { id: c.id.clone(), name: c.name.clone(), arguments: c.input.clone() })
            .collect();
        push(&cell, Msg::assistant_calls(reply.text.clone(), recs)).await;

        for call in &reply.calls {
            // A pause between calls stops the batch; unanswered calls are
            // dropped from the wire on resume (see llm::wire_messages).
            if cell.data.read().await.cancel {
                if take_cancel(&cell, "paused by operator").await {
                    return;
                }
            }
            if !run_call(&state, &cell, &deps, call).await {
                return; // paused while a permission prompt was open
            }
        }
    }
}

/// Execute one tool call end to end. Returns false when the session paused.
async fn run_call(state: &Arc<AppState>, cell: &Arc<SessionCell>, deps: &EngineDeps, call: &Call) -> bool {
    let tool = call.name.as_str();
    let call_id = call.id.as_str();
    let input = &call.input;

    // Task (subagent) is engine-owned.
    if tool == "Task" {
        let result = run_subagent(state, cell, input).await;
        deliver(cell, call_id, "Task", result).await;
        return true;
    }

    let validated = match tools::validate(tool, input) {
        Ok(map) => map,
        Err(e) => {
            deliver(cell, call_id, tool, Err(e)).await;
            return true;
        }
    };

    // Permission gate — prompts pause the loop, never fail open.
    let (mode, always) = {
        let s = cell.data.read().await;
        (s.mode.clone(), s.always_allow.clone())
    };
    let allowed = match permissions::gate(&mode, tool, input, &always) {
        Decision::Allow => true,
        Decision::Denied { by } => {
            deliver(cell, call_id, tool, Err(format!("denied by {by}"))).await;
            return true;
        }
        Decision::NeedPrompt => {
            if !wait_permission(cell, call_id, tool, input).await {
                return false;
            }
            let mut s = cell.data.write().await;
            let d = s.decision.take().unwrap_or_else(|| "deny".into());
            if d == "always" {
                s.always_allow.insert(permissions::always_key(tool, input));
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
        deliver(cell, call_id, tool, Err("denied by the user".into())).await;
        return true;
    }

    cell.emit(json!({"type": "tool_start", "call_id": call_id, "tool": tool, "input": preview_input(input)}));
    let t0 = std::time::Instant::now();
    let ctx = {
        let s = cell.data.read().await;
        ToolCtx {
            workspace: s.workspace.clone(),
            checkpoints_root: deps.checkpoints_root.clone(),
            session_id: s.id.clone(),
            todos: Arc::clone(&s.todos),
        }
    };
    let res = tools::execute(tool, &validated, &ctx).await;
    let ms = t0.elapsed().as_millis() as u64;
    cell.emit(json!({"type": "tool_end", "call_id": call_id, "tool": tool, "ok": res.ok, "ms": ms, "summary": res.summary}));
    let verdict = if res.ok { "ok" } else { "error" };
    push(cell, Msg::tool(call_id, tool, format!("RESULT {call_id} {tool} {verdict} — {}", res.summary))).await;
    true
}

/// If a pause was requested, apply it and return true.
async fn take_cancel(cell: &Arc<SessionCell>, reason: &str) -> bool {
    let mut s = cell.data.write().await;
    if !s.cancel {
        return false;
    }
    s.cancel = false;
    s.status = Status::Paused { reason: reason.into() };
    s.pending = None;
    s.touch();
    cell.log_status(&s.status);
    cell.emit(json!({"type": "status", "status": s.status.clone()}));
    true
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
    let line = match result {
        Ok(s) => format!("RESULT {call_id} {tool} ok — {s}"),
        Err(e) => format!("RESULT {call_id} {tool} error — {e}"),
    };
    push(cell, Msg::tool(call_id, tool, line)).await;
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

/// Returns true when a decision was recorded; false when cancelled/paused.
async fn wait_permission(cell: &Arc<SessionCell>, call_id: &str, tool: &str, input: &Value) -> bool {
    let preview = permissions::preview_for(tool, input);
    let class = tools::class_of(tool).to_string();
    let always_label = permissions::always_label(tool, input);
    {
        let mut s = cell.data.write().await;
        s.status = Status::WaitingPermission;
        s.decision = None;
        s.pending = Some(PendingPermission {
            call_id: call_id.to_string(),
            tool: tool.to_string(),
            input: input.clone(),
            preview: preview.clone(),
            class: class.clone(),
        });
        s.touch();
        cell.log_status(&s.status);
        cell.emit(json!({"type": "status", "status": s.status.clone()}));
        cell.emit(json!({
            "type": "permission",
            "call_id": call_id,
            "tool": tool,
            "class": class,
            "input": preview_input(input),
            "preview": preview,
            "always_label": always_label,
        }));
    }
    loop {
        // Notify stores a permit even if the POST lands before we await.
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

/// Compaction: one plain-text model call; older messages collapse into a
/// summary, the most recent ones are kept verbatim.
async fn compact(cell: &Arc<SessionCell>, deps: &EngineDeps) -> Result<(), ChatError> {
    let (mut msgs, workspace) = {
        let s = cell.data.read().await;
        (s.messages.clone(), s.workspace.display().to_string())
    };
    msgs.push(Msg::user(COMPACTION_INSTRUCTION));
    let reply = deps.llm.chat(&system_prompt(&workspace), &msgs, false).await?;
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
    Ok(())
}

/// Task tool: spawn a linked child session — `explore` runs read-only
/// (plan mode), `general-purpose` inherits the parent's mode. The parent waits
/// for the child's final text; both sessions are visible in /sessions.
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
