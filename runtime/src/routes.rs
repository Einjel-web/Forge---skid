//! HTTP API: sessions · events(SSE) · providers · checkpoints ·
//! diagnostics · health · doctor · cost · permission · /ui.
//!
//! Bound to 127.0.0.1 only. Every request must carry a loopback Host header
//! (blocks DNS-rebinding pages), and state-changing requests must come from
//! FORGE's own origin (blocks cross-site requests from other web pages).

use std::convert::Infallible;
use std::path::PathBuf;
use std::sync::Arc;

use axum::{
    extract::{Path as AxPath, Query, Request, State as St, Json},
    http::{header, Method, StatusCode, Uri},
    middleware::{self, Next},
    response::{
        sse::{Event, KeepAlive, Sse},
        IntoResponse, Redirect, Response,
    },
    routing::{get, post},
    Router,
};
use futures::stream::{self, Stream};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::engine::session::Status;
use crate::state::AppState;

pub fn router(state: Arc<AppState>) -> Router {
    Router::new()
        .route("/health", get(health))
        .route("/sessions", get(list_sessions).post(create_session))
        .route("/sessions/{id}", get(get_session))
        .route("/sessions/{id}/messages", post(add_message))
        .route("/sessions/{id}/pause", post(pause))
        .route("/sessions/{id}/resume", post(resume))
        .route("/permission", post(permission))
        .route("/events", get(events))
        .route("/models", get(models))
        .route("/settings/providers", get(get_providers).post(set_providers))
        .route("/settings/providers/test", post(test_provider))
        .route("/checkpoints", get(checkpoints))
        .route("/checkpoints/restore", post(restore))
        .route("/diagnostics", get(diagnostics))
        .route("/diagnostics/dump", post(diag_dump))
        .route("/doctor", get(doctor))
        .route("/cost", get(cost))
        .route("/ui", get(ui_redirect))
        .route("/ui/", get(ui_root))
        .route("/ui/{*path}", get(ui_file))
        .fallback(spa_fallback)
        .layer(middleware::from_fn_with_state(Arc::clone(&state), guard))
        .with_state(state)
}

/// Loopback-only request guard (see module docs).
async fn guard(St(state): St<Arc<AppState>>, req: Request, next: Next) -> Response {
    let port = state.config.port;
    let host_ok = req
        .headers()
        .get(header::HOST)
        .and_then(|h| h.to_str().ok())
        .map(|h| host_allowed(h, port))
        .unwrap_or(false);
    if !host_ok {
        return err(StatusCode::FORBIDDEN, "forbidden host — FORGE only answers http://127.0.0.1 or http://localhost");
    }
    let safe = matches!(*req.method(), Method::GET | Method::HEAD | Method::OPTIONS);
    if !safe {
        let origin = req.headers().get(header::ORIGIN).and_then(|h| h.to_str().ok());
        if let Some(o) = origin {
            if !origin_allowed(o, port) {
                return err(StatusCode::FORBIDDEN, "cross-origin request refused");
            }
        }
    }
    next.run(req).await
}

pub fn host_allowed(host: &str, port: u16) -> bool {
    let h = host.trim().to_ascii_lowercase();
    h == format!("127.0.0.1:{port}") || h == format!("localhost:{port}") || h == format!("[::1]:{port}")
}

pub fn origin_allowed(origin: &str, port: u16) -> bool {
    let o = origin.trim().to_ascii_lowercase();
    o == format!("http://127.0.0.1:{port}")
        || o == format!("http://localhost:{port}")
        || o == "tauri://localhost"
        || o == "http://tauri.localhost"
        || o == "https://tauri.localhost"
}

fn err(code: StatusCode, message: &str) -> Response {
    (code, Json(json!({"error": {"message": message}}))).into_response()
}

// ---------------------------------------------------------------------------
// Health / doctor / cost / models
// ---------------------------------------------------------------------------

async fn health(St(state): St<Arc<AppState>>) -> Json<Value> {
    let sessions = state.sessions.read().await.len();
    let last = state.last_provider.read().await.clone();
    let settings = state.deps.llm.settings();
    let mut usable: Vec<String> = Vec::new();
    for p in settings.providers.iter().filter(|p| p.usable()) {
        // A local server only counts when it is actually running (a refused
        // loopback connection fails instantly; a resolved model is cached).
        if crate::engine::llm::is_loopback_url(&p.base_url) {
            let probe = tokio::time::timeout(std::time::Duration::from_secs(2), state.deps.llm.resolve_model(p)).await;
            if !matches!(probe, Ok(Ok(_))) {
                continue;
            }
        }
        usable.push(p.id.clone());
    }
    Json(json!({
        "status": if usable.is_empty() { "needs-setup" } else { "ok" },
        "service": "forge-runtime",
        "version": env!("CARGO_PKG_VERSION"),
        "uptime_secs": crate::engine::session::now().saturating_sub(state.started),
        "sessions": sessions,
        "providers": usable,
        "last_provider": last,
        "workspace": state.config.workspace.display().to_string(),
    }))
}

async fn doctor(St(state): St<Arc<AppState>>) -> Json<Value> {
    Json(crate::doctor::run(&state).await)
}

async fn cost(St(state): St<Arc<AppState>>, Query(q): Query<CostQ>) -> Json<Value> {
    let mut total_in = 0u64;
    let mut total_out = 0u64;
    let mut per_session = Vec::new();
    for (id, cell) in state.sessions.read().await.clone() {
        let s = cell.data.read().await;
        total_in += s.tokens_in;
        total_out += s.tokens_out;
        per_session.push(json!({"id": id, "tokens_in_est": s.tokens_in, "tokens_out_est": s.tokens_out}));
    }
    let scope = match q.session {
        Some(sid) => per_session.into_iter().filter(|p| p["id"] == sid.as_str()).collect::<Vec<_>>(),
        None => per_session,
    };
    Json(json!({
        "tokens_in_est": total_in,
        "tokens_out_est": total_out,
        "sessions": scope,
        "note": "token counts as reported by the provider (estimated when it reports none)",
    }))
}

#[derive(Deserialize)]
struct CostQ {
    session: Option<String>,
}

/// Which model each usable provider will use (configured or auto-picked).
async fn models(St(state): St<Arc<AppState>>) -> Json<Value> {
    let mut out = Vec::new();
    for p in state.deps.llm.settings().providers.iter().filter(|p| p.usable()) {
        match state.deps.llm.resolve_model(p).await {
            Ok(m) => out.push(json!({"provider": p.id, "model": m})),
            Err(e) => out.push(json!({"provider": p.id, "error": e})),
        }
    }
    Json(json!({"models": out}))
}

// ---------------------------------------------------------------------------
// Provider settings (keys are write-only: GET never returns them)
// ---------------------------------------------------------------------------

async fn get_providers(St(state): St<Arc<AppState>>) -> Json<Value> {
    Json(state.deps.llm.public_settings())
}

async fn set_providers(St(state): St<Arc<AppState>>, Json(body): Json<Value>) -> Response {
    match state.deps.llm.update(&body) {
        Ok(()) => {
            state.ring.push("info", "settings", "model provider settings saved");
            state.emit_global(json!({"type": "providers.updated"}));
            Json(state.deps.llm.public_settings()).into_response()
        }
        Err(e) => err(StatusCode::UNPROCESSABLE_ENTITY, &e),
    }
}

#[derive(Deserialize)]
struct TestBody {
    id: String,
}

/// Check a provider without spending tokens: list its models and resolve the
/// one FORGE would use.
async fn test_provider(St(state): St<Arc<AppState>>, Json(body): Json<TestBody>) -> Response {
    let settings = state.deps.llm.settings();
    let Some(p) = settings.providers.iter().find(|p| p.id == body.id) else {
        return err(StatusCode::NOT_FOUND, "no such provider");
    };
    if p.needs_key() && p.api_key.trim().is_empty() {
        return err(StatusCode::UNPROCESSABLE_ENTITY, &format!("{}: no API key set", p.id));
    }
    match state.deps.llm.list_models(p).await {
        Ok(ids) => {
            let model = state.deps.llm.resolve_model(p).await;
            Json(json!({
                "ok": model.is_ok(),
                "models_available": ids.len(),
                "model": model.as_ref().ok(),
                "error": model.err(),
            }))
            .into_response()
        }
        Err(e) => err(StatusCode::BAD_GATEWAY, &e),
    }
}

// ---------------------------------------------------------------------------
// Sessions
// ---------------------------------------------------------------------------

async fn list_sessions(St(state): St<Arc<AppState>>) -> Json<Value> {
    let mut out = Vec::new();
    for (_id, cell) in state.sessions.read().await.clone() {
        let s = cell.data.read().await;
        out.push(json!({
            "id": s.id.clone(),
            "title": s.title.clone(),
            "status": s.status.clone(),
            "mode": s.mode.clone(),
            "updated": s.updated,
            "created": s.created,
            "messages": s.messages.len(),
            "est_tokens": s.est_tokens(),
            "parent": s.parent.clone(),
            "engine_alive": cell.engine_alive.load(std::sync::atomic::Ordering::SeqCst),
        }));
    }
    out.sort_by_key(|v| std::cmp::Reverse(v["updated"].as_u64().unwrap_or(0)));
    Json(json!({"sessions": out}))
}

async fn get_session(St(state): St<Arc<AppState>>, AxPath(id): AxPath<String>) -> Response {
    // Disk-first so a restart still lists old sessions (§6.6 recovery).
    let Some(cell) = state.load_from_disk(&id).await else {
        return err(StatusCode::NOT_FOUND, &format!("no session {id}"));
    };
    let s = cell.data.read().await;
    let todos = s.todos.read().await.clone();
    Json(json!({
        "id": s.id.clone(),
        "title": s.title.clone(),
        "status": s.status.clone(),
        "mode": s.mode.clone(),
        "workspace": s.workspace.display().to_string(),
        "messages": s.messages.clone(),
        "always_allow": s.always_allow.iter().cloned().collect::<Vec<_>>(),
        "todos": todos,
        "pending": s.pending.clone(),
        "tokens_in_est": s.tokens_in,
        "tokens_out_est": s.tokens_out,
        "parent": s.parent.clone(),
        "created": s.created,
        "updated": s.updated,
        "engine_alive": cell.engine_alive.load(std::sync::atomic::Ordering::SeqCst),
    }))
    .into_response()
}

#[derive(Deserialize)]
struct CreateBody {
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    workspace: Option<String>,
    #[serde(default)]
    mode: Option<String>,
    #[serde(default)]
    task: Option<String>,
}

async fn create_session(
    St(state): St<Arc<AppState>>,
    Json(body): Json<CreateBody>,
) -> Response {
    let mode = body.mode.unwrap_or_else(|| "default".into());
    if !["default", "acceptEdits", "plan", "bypassPermissions"].contains(&mode.as_str()) {
        return err(StatusCode::UNPROCESSABLE_ENTITY, "mode must be default | acceptEdits | plan | bypassPermissions");
    }
    let title = body
        .title
        .clone()
        .filter(|t| !t.trim().is_empty())
        .unwrap_or_else(|| body.task.clone().unwrap_or_else(|| "New session".into()));
    let ws = body.workspace.as_ref().map(PathBuf::from);
    let cell = state.create_session(&title, ws, &mode).await;
    if let Some(task) = body.task.filter(|t| !t.trim().is_empty()) {
        {
            let mut s = cell.data.write().await;
            let msg = crate::engine::session::Msg::user(task);
            s.messages.push(msg.clone());
            s.touch();
            cell.log_msg(&msg);
            cell.emit(json!({"type": "message", "msg": msg}));
        }
    }
    state.start_engine(Arc::clone(&cell));
    let id = cell.data.read().await.id.clone();
    Json(json!({"id": id})).into_response()
}

#[derive(Deserialize)]
struct MessageBody {
    text: String,
}

async fn add_message(
    St(state): St<Arc<AppState>>,
    AxPath(id): AxPath<String>,
    Json(body): Json<MessageBody>,
) -> Response {
    if body.text.trim().is_empty() {
        return err(StatusCode::UNPROCESSABLE_ENTITY, "text must not be empty");
    }
    let Some(cell) = state.load_from_disk(&id).await else {
        return err(StatusCode::NOT_FOUND, &format!("no session {id}"));
    };
    {
        let s = cell.data.read().await;
        if matches!(s.status, Status::Running | Status::WaitingPermission) {
            return err(StatusCode::CONFLICT, "session is busy — pause it first (nothing is overwritten)");
        }
    }
    {
        let mut s = cell.data.write().await;
        s.cancel = false;
        s.status = Status::Running;
        let msg = crate::engine::session::Msg::user(body.text);
        s.messages.push(msg.clone());
        s.touch();
        cell.log_msg(&msg);
        cell.emit(json!({"type": "message", "msg": msg}));
        cell.log_status(&s.status);
        cell.emit(json!({"type": "status", "status": s.status.clone()}));
    }
    if !state.start_engine(Arc::clone(&cell)) {
        return err(StatusCode::CONFLICT, "engine is still stopping — retry in a moment");
    }
    Json(json!({"ok": true})).into_response()
}

async fn pause(St(state): St<Arc<AppState>>, AxPath(id): AxPath<String>) -> Response {
    let Some(cell) = state.get(&id).await else {
        return err(StatusCode::NOT_FOUND, &format!("no session {id}"));
    };
    {
        let mut s = cell.data.write().await;
        s.cancel = true;
        if matches!(s.status, Status::Running | Status::WaitingPermission) {
            s.status = Status::Paused {
                reason: "paused by operator".into(),
            };
            s.pending = None;
        }
        s.touch();
        cell.log_status(&s.status);
        cell.emit(json!({"type": "status", "status": s.status.clone()}));
    }
    // Wake a stream-in-flight or a permission wait so the loop can stop.
    cell.wake.notify_one();
    Json(json!({"ok": true})).into_response()
}

async fn resume(St(state): St<Arc<AppState>>, AxPath(id): AxPath<String>) -> Response {
    let Some(cell) = state.load_from_disk(&id).await else {
        return err(StatusCode::NOT_FOUND, &format!("no session {id}"));
    };
    {
        let mut s = cell.data.write().await;
        if matches!(s.status, Status::Running | Status::WaitingPermission) {
            return err(StatusCode::CONFLICT, "session is already running");
        }
        s.cancel = false;
        s.status = Status::Running;
        s.touch();
        cell.log_status(&s.status);
        cell.emit(json!({"type": "status", "status": s.status.clone()}));
    }
    if !state.start_engine(Arc::clone(&cell)) {
        return err(StatusCode::CONFLICT, "engine is still stopping — retry in a moment");
    }
    Json(json!({"ok": true})).into_response()
}

// ---------------------------------------------------------------------------
// Permission modal (§7.4): allow-once · always · deny
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
struct PermissionBody {
    session_id: String,
    call_id: String,
    decision: String, // allow-once | always | deny
}

async fn permission(St(state): St<Arc<AppState>>, Json(body): Json<PermissionBody>) -> Response {
    if !["allow-once", "always", "deny"].contains(&body.decision.as_str()) {
        return err(
            StatusCode::UNPROCESSABLE_ENTITY,
            "decision must be allow-once | always | deny",
        );
    }
    let Some(cell) = state.get(&body.session_id).await else {
        return err(StatusCode::NOT_FOUND, "no such session");
    };
    {
        let mut s = cell.data.write().await;
        let Some(pending) = s.pending.clone() else {
            return err(StatusCode::CONFLICT, "no permission pending (nothing to decide — no silent no-op)");
        };
        if pending.call_id != body.call_id {
            return err(
                StatusCode::CONFLICT,
                &format!("call_id mismatch: pending {} got {}", pending.call_id, body.call_id),
            );
        }
        s.decision = Some(body.decision.clone());
    }
    cell.wake.notify_one();
    (StatusCode::ACCEPTED, Json(json!({"ok": true}))).into_response()
}

// ---------------------------------------------------------------------------
// Events (SSE)
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
struct EventsQ {
    session: Option<String>,
}

async fn events(
    St(state): St<Arc<AppState>>,
    Query(q): Query<EventsQ>,
) -> Sse<impl Stream<Item = Result<Event, Infallible>>> {
    let rx = match q.session {
        Some(sid) => match state.get(&sid).await {
            Some(cell) => cell.events.subscribe(),
            None => {
                // No live cell — fall back to a one-shot notice on the global
                // bus so the stream is never silently empty.
                state.global_events.subscribe()
            }
        },
        None => state.global_events.subscribe(),
    };
    let stream = stream::unfold(rx, |mut rx| async move {
        loop {
            match rx.recv().await {
                Ok(v) => {
                    let data = v.to_string();
                    if data.len() > 512_000 {
                        continue; // never ship a megabyte frame
                    }
                    return Some((Ok(Event::default().data(data)), rx));
                }
                Err(broadcast_err::Lagged(_)) => continue,
                Err(broadcast_err::Closed) => return None,
            }
        }
    });
    Sse::new(stream).keep_alive(KeepAlive::default())
}

use tokio::sync::broadcast::error::RecvError as broadcast_err;

// ---------------------------------------------------------------------------
// Checkpoints (§6.3)
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
struct CheckpointQ {
    session: String,
}

async fn checkpoints(St(state): St<Arc<AppState>>, Query(q): Query<CheckpointQ>) -> Json<Value> {
    let list = crate::tools::fs_tx::list_checkpoints(&state.config.checkpoints_dir(), &q.session);
    Json(json!({"session": q.session, "checkpoints": list}))
}

#[derive(Deserialize)]
struct RestoreBody {
    session: String,
    n: u64,
}

async fn restore(St(state): St<Arc<AppState>>, Json(body): Json<RestoreBody>) -> Response {
    match crate::tools::fs_tx::restore_checkpoint(
        &state.config.checkpoints_dir(),
        &body.session,
        body.n,
    ) {
        Ok(msg) => {
            state.ring.push("info", "checkpoint", msg.clone());
            state.emit_global(json!({"type": "checkpoint.restored", "session": body.session, "n": body.n}));
            Json(json!({"ok": true, "message": msg})).into_response()
        }
        Err(e) => err(StatusCode::UNPROCESSABLE_ENTITY, &e.0),
    }
}

// ---------------------------------------------------------------------------
// Diagnostics (§9)
// ---------------------------------------------------------------------------

async fn diagnostics(St(state): St<Arc<AppState>>) -> Json<Value> {
    Json(json!({
        "ring": state.ring.entries(),
        "last_provider": state.last_provider.read().await.clone(),
        "uptime_secs": crate::engine::session::now().saturating_sub(state.started),
    }))
}

async fn diag_dump(St(state): St<Arc<AppState>>) -> Response {
    match state.ring.dump(&state.config.diagnostics_dir()) {
        Ok(path) => Json(json!({"ok": true, "path": path.display().to_string()})).into_response(),
        Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()),
    }
}

// ---------------------------------------------------------------------------
// Built UI (§3) — dependency-free static file serving with path containment.
// ---------------------------------------------------------------------------

async fn ui_root(St(state): St<Arc<AppState>>) -> Response {
    serve_ui(&state.config.ui_dir, "")
}

/// `/ui` (no trailing slash) MUST redirect: the bundle uses relative asset
/// URLs (vite `base: './'`), and from `/ui` they would resolve to the server
/// root — the browser then gets HTML for JS (module MIME block) and renders
/// a black window (the v1.0.0/v1.0.1 field failure).
async fn ui_redirect() -> Redirect {
    Redirect::permanent("/ui/")
}

/// SPA fallback — but never for asset-looking paths: serving `index.html`
/// (text/html) for a .js/.css request is exactly how a page dies silently.
async fn spa_fallback(St(state): St<Arc<AppState>>, uri: Uri) -> Response {
    let path = uri.path();
    if let Some(dot) = path.rfind('.') {
        let ext = path[dot + 1..].to_ascii_lowercase();
        if matches!(
            ext.as_str(),
            "js" | "mjs"
                | "cjs"
                | "css"
                | "map"
                | "svg"
                | "png"
                | "jpg"
                | "jpeg"
                | "webp"
                | "gif"
                | "woff"
                | "woff2"
                | "ico"
                | "json"
                | "txt"
                | "wasm"
        ) {
            return err(StatusCode::NOT_FOUND, "asset not found");
        }
    }
    serve_ui(&state.config.ui_dir, "")
}

async fn ui_file(St(state): St<Arc<AppState>>, AxPath(path): AxPath<String>) -> Response {
    serve_ui(&state.config.ui_dir, &path)
}

fn serve_ui(ui_dir: &PathBuf, rel: &str) -> Response {
    let rel = rel.trim_start_matches('/');
    if rel.contains('\0') {
        return err(StatusCode::BAD_REQUEST, "bad path");
    }
    let base = match std::fs::canonicalize(ui_dir) {
        Ok(b) => b,
        Err(_) => {
            return (
                StatusCode::SERVICE_UNAVAILABLE,
                "UI bundle not found next to forge-runtime — rebuild the app (FORGE_UI_DIR points nowhere)",
            )
                .into_response();
        }
    };
    let target = if rel.is_empty() {
        base.join("index.html")
    } else {
        base.join(rel)
    };
    // Containment: canonicalize the deepest existing part (file must exist).
    let real = match std::fs::canonicalize(&target) {
        Ok(t) => t,
        Err(_) => return err(StatusCode::NOT_FOUND, "not found"),
    };
    if !real.starts_with(&base) {
        return err(StatusCode::FORBIDDEN, "path escapes ui root");
    }
    let bytes = match std::fs::read(&real) {
        Ok(b) => b,
        Err(e) => return err(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()),
    };
    let ext = real
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let ctype = match ext.as_str() {
        "html" => "text/html; charset=utf-8",
        "js" => "text/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "woff2" => "font/woff2",
        "json" => "application/json",
        "map" => "application/json",
        "ico" => "image/x-icon",
        _ => "application/octet-stream",
    };
    let cache = if ext == "html" || rel.is_empty() {
        "no-store"
    } else {
        "public, max-age=31536000, immutable"
    };
    Response::builder()
        .header(header::CONTENT_TYPE, ctype)
        .header(header::CACHE_CONTROL, cache)
        .body(axum::body::Body::from(bytes))
        .unwrap_or_else(|_| err(StatusCode::INTERNAL_SERVER_ERROR, "response build failed"))
}

#[allow(dead_code)]
fn _uri_placeholder(_: Uri) {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_check() {
        assert!(host_allowed("127.0.0.1:20141", 20141));
        assert!(host_allowed("localhost:20141", 20141));
        assert!(!host_allowed("evil.example:20141", 20141));
        assert!(!host_allowed("127.0.0.1:80", 20141));
        assert!(!host_allowed("192.168.1.5:20141", 20141));
    }

    #[test]
    fn origin_check() {
        assert!(origin_allowed("http://127.0.0.1:20141", 20141));
        assert!(!origin_allowed("https://evil.example", 20141));
        assert!(!origin_allowed("null", 20141));
    }
}
