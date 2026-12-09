//! FORGE desktop shell (§7): frameless window, window controls via Tauri
//! commands, spawns `forge-runtime` (which manages the bridge child and
//! serves the UI).
//!
//! Startup contract (user-facing reliability):
//! - NO console windows ever (CREATE_NO_WINDOW) — output goes to a log file.
//! - The window is not allowed to paint until the runtime answers /health.
//! - If anything fails, the window shows an explicit error page with the
//!   reason and the log path — never a blank window, never a silent error.

use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use tauri::{Manager, WebviewWindow};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const RUNTIME_PORT: u16 = 20141;
const HEALTH_TIMEOUT: Duration = Duration::from_secs(20);

pub struct RuntimeState {
    child: Mutex<Option<Child>>,
    spawn_error: Mutex<Option<String>>,
    startup_error: Mutex<Option<String>>,
    pid: Mutex<Option<u32>>,
    log_path: Mutex<Option<String>>,
    health_ok: Mutex<bool>,
}

impl Default for RuntimeState {
    fn default() -> Self {
        Self {
            child: Mutex::new(None),
            spawn_error: Mutex::new(None),
            startup_error: Mutex::new(None),
            pid: Mutex::new(None),
            log_path: Mutex::new(None),
            health_ok: Mutex::new(false),
        }
    }
}

fn home_dir() -> PathBuf {
    std::env::var("HOME")
        .or_else(|_| std::env::var("USERPROFILE"))
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from("."))
}

fn data_dir() -> PathBuf {
    std::env::var("FORGE_DATA_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|_| {
            std::env::var("LOCALAPPDATA")
                .map(PathBuf::from)
                .or_else(|_| std::env::var("HOME").map(PathBuf::from))
                .map(|base| base.join(".forge"))
                .unwrap_or_else(|_| home_dir().join(".forge"))
        })
}

/// Never show a console for children we spawn from the GUI process.
fn no_console(cmd: &mut Command) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    #[cfg(not(windows))]
    {
        let _ = cmd;
    }
}

/// Locate the packaged runtime: `resources/app/` (v1.0.1 layout), then the
/// flat legacy layout, then beside the current exe (dev builds).
/// Depth-limited BFS for a file/dir name — the install layout must not be
/// allowed to silently break the app (v1.0.x: resources moved between
/// releases; every plausible tree is searched instead of guessed).
fn find_named(dir: &Path, name: &str, depth: usize) -> Option<PathBuf> {
    if depth == 0 {
        return None;
    }
    let direct = dir.join(name);
    if direct.exists() {
        return Some(direct);
    }
    let entries = std::fs::read_dir(dir).ok()?;
    for entry in entries.flatten() {
        let p = entry.path();
        if p.is_dir() {
            if let Some(found) = find_named(&p, name, depth - 1) {
                return Some(found);
            }
        }
    }
    None
}

fn layout_roots(res: &Path) -> Vec<PathBuf> {
    let mut roots = vec![res.to_path_buf()];
    if let Ok(cur) = std::env::current_exe() {
        if let Some(dir) = cur.parent() {
            roots.push(dir.to_path_buf());
        }
    }
    roots
}

fn runtime_exe(res: &Path) -> Result<PathBuf, String> {
    let exe_name = if cfg!(windows) {
        "forge-runtime.exe"
    } else {
        "forge-runtime"
    };
    for root in layout_roots(res) {
        if let Some(found) = find_named(&root, exe_name, 3) {
            return Ok(found);
        }
    }
    Err(format!(
        "forge-runtime not found under {} — the install is incomplete; reinstall FORGE",
        res.display()
    ))
}

/// Poll /health until the runtime answers — the window must not paint first.
/// The child is dead? (spawned-but-exited is the common field failure — it
/// must surface in <1s with the real reason, not as a 20s "timeout".)
fn child_exited(state: &RuntimeState) -> Option<String> {
    let mut slot = state.child.lock().ok()?;
    let child = slot.as_mut()?;
    match child.try_wait() {
        Ok(Some(status)) => Some(match status.code() {
            Some(c) => format!("the runtime process exited immediately (exit code {c})"),
            None => "the runtime process was terminated".to_string(),
        }),
        _ => None,
    }
}

/// Poll /health until the runtime answers — with child-liveness checks and a
/// visible "starting" page so the wait is never blank and never blind.
fn wait_for_health(app: &tauri::AppHandle, state: &RuntimeState) -> Result<(), String> {
    let port = RUNTIME_PORT;
    let deadline = Instant::now() + HEALTH_TIMEOUT;
    let mut last_err: Option<String> = None;
    let mut attempts: u32 = 0;
    let mut shown_starting = false;
    loop {
        if let Some(msg) = child_exited(state) {
            return Err(format!("{msg} — its last output is below"));
        }
        match TcpStream::connect(("127.0.0.1", port)) {
            Ok(mut s) => {
                let _ = s.set_read_timeout(Some(Duration::from_secs(2)));
                let _ = s.write_all(
                    format!("GET /health HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n")
                        .as_bytes(),
                );
                let mut buf = String::new();
                let _ = s.read_to_string(&mut buf);
                if buf.contains("forge-runtime") {
                    return Ok(());
                }
                last_err = Some(format!("port {port} answered but not the FORGE runtime"));
            }
            Err(e) => last_err = Some(format!("connect 127.0.0.1:{port}: {e}")),
        }
        attempts += 1;
        if attempts >= 4 && !shown_starting {
            // ~1s in: show live progress instead of a blank window.
            show_page(app, &starting_page_html());
            shown_starting = true;
        }
        if Instant::now() >= deadline {
            let mut msg = format!(
                "the runtime did not answer /health within {}s ({})",
                HEALTH_TIMEOUT.as_secs(),
                last_err.as_deref().unwrap_or("no attempt yet"),
            );
            let log = state
                .log_path
                .lock()
                .ok()
                .and_then(|g| g.clone())
                .unwrap_or_else(|| data_dir().join("runtime.log").display().to_string());
            if read_log_tail(&log, 8 * 1024, 40).trim().is_empty() {
                msg.push_str(
                    " — the runtime produced no output at all; antivirus is likely blocking it (allow/restore forge-runtime.exe, then relaunch)",
                );
            }
            return Err(msg);
        }
        std::thread::sleep(Duration::from_millis(250));
    }
}

/// Spawn `forge-runtime` with an explicit workspace, a log file for all of
/// its output, and the packaged UI directory.
fn spawn_runtime(app: &tauri::AppHandle, state: &RuntimeState) -> Result<(), String> {
    // Preflight: the port must be grabbable. A stale FORGE runtime, another
    // program, or a Windows reserved/excluded port range would otherwise kill
    // the fresh runtime AFTER spawn — invisible without this check.
    if let Err(e) = std::net::TcpListener::bind(("127.0.0.1", RUNTIME_PORT)) {
        return Err(format!(
            "port {RUNTIME_PORT} is unavailable ({e}) — another program, a stale FORGE runtime from an earlier launch, or a Windows reserved port range is holding it. Close it or restart Windows, then relaunch FORGE"
        ));
    }
    let res = app.path().resource_dir().map_err(|e| e.to_string())?;
    let exe = runtime_exe(&res)?;

    let workspace = home_dir().join("Documents").join("Forge");
    let _ = std::fs::create_dir_all(&workspace);

    let data = data_dir();
    let _ = std::fs::create_dir_all(&data);
    let log = data.join("runtime.log");
    let log_file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&log)
        .map_err(|e| format!("cannot open log {}: {e}", log.display()))?;
    let log_err = log_file
        .try_clone()
        .map_err(|e| format!("cannot clone log handle: {e}"))?;

    let mut cmd = Command::new(&exe);
    cmd.current_dir(&workspace)
        .env("FORGE_WORKSPACE", &workspace)
        .env("FORGE_DATA_DIR", &data)
        .stdin(Stdio::null())
        .stdout(Stdio::from(log_file))
        .stderr(Stdio::from(log_err));
    no_console(&mut cmd);

    // Packaged UI: layout-proof BFS (ui/ or ui-dist/ containing index.html)
    // from the resource dir and from this exe's folder. Never override an
    // explicit FORGE_UI_DIR (first-run calibration / tests rely on it).
    if std::env::var_os("FORGE_UI_DIR").is_none() {
        let mut found_ui: Option<PathBuf> = None;
        'search: for root in layout_roots(&res) {
            for name in ["ui", "ui-dist"] {
                if let Some(p) = find_named(&root, name, 3) {
                    if p.join("index.html").exists() {
                        found_ui = Some(p);
                        break 'search;
                    }
                }
            }
        }
        if let Some(ui) = found_ui {
            cmd.env("FORGE_UI_DIR", &ui);
        }
    }

    let child = cmd.spawn().map_err(|e| format!("spawn {}: {e}", exe.display()))?;
    let pid = child.id();
    *state.child.lock().unwrap() = Some(child);
    *state.pid.lock().unwrap() = Some(pid);
    *state.log_path.lock().unwrap() = Some(log.display().to_string());
    Ok(())
}

fn percent_encode(data: &str) -> String {
    let mut out = String::with_capacity(data.len() * 2);
    for b in data.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' | b'/' | b':' => {
                out.push(b as char)
            }
            b' ' => out.push_str("%20"),
            b'\n' => out.push_str("%0A"),
            b'\r' => {}
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// The window's failure surface: reason + log path, never blank.
fn error_page_html(title: &str, detail: &str, log: &str, tail: &str) -> String {
    let esc = |s: &str| {
        s.replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
            .replace('"', "&quot;")
    };
    format!(
        r#"<!doctype html><html><head><meta charset="utf-8"><title>FORGE</title>
<style>body{{background:#09090b;color:#e4e4e7;font-family:Segoe UI,system-ui,sans-serif;display:flex;align-items:center;justify-content:center;height:100vh;margin:0;overflow:auto}}main{{max-width:680px;padding:32px}}h1{{font-size:20px;color:#f87171}}h2{{font-size:12px;color:#71717a;margin:18px 0 6px;text-transform:uppercase;letter-spacing:.08em}}p,li{{font-size:13px;line-height:1.6;color:#a1a1aa}}code{{background:#18181b;padding:2px 6px;border-radius:4px;font-size:12px}}pre{{background:#18181b;color:#d4d4d8;padding:12px;border-radius:6px;font-size:11px;line-height:1.5;max-height:280px;overflow:auto;white-space:pre-wrap;word-break:break-all;margin:6px 0 4px}}.t{{color:#f87171;font-weight:600}}</style></head>
<body><main>
<h1>FORGE could not start</h1>
<p class="t">{title}</p>
<p>{detail}</p>
<h2>Last output from runtime.log</h2>
<pre>{tail}</pre>
<ul>
<li>Full log: <code>{log}</code></li>
<li>Antivirus quarantined something? Restore/allow <code>forge-runtime.exe</code> — nothing here phones home.</li>
<li>Port {port} held by another program or a Windows reserved range? Close it or restart Windows.</li>
<li>An incomplete install is fixed by running the setup exe again.</li>
</ul>
</main></body></html>"#,
        title = esc(title),
        detail = esc(detail),
        log = esc(log),
        tail = if tail.trim().is_empty() {
            "(no output yet — if this persists, antivirus is likely blocking the runtime before it starts)".to_string()
        } else {
            esc(tail)
        },
        port = RUNTIME_PORT,
    )
}

/// Last lines of the runtime log (bounded) — the diagnostic page shows the
/// CONTENT, not just the path: the user should never have to open a file to
/// learn why something failed.
fn read_log_tail(path: &str, max_bytes: u64, max_lines: usize) -> String {
    use std::io::{Read, Seek, SeekFrom};
    let mut f = match std::fs::File::open(path) {
        Ok(f) => f,
        Err(_) => return String::new(),
    };
    let len = f.metadata().map(|m| m.len()).unwrap_or(0);
    let seeked = len > max_bytes;
    if seeked {
        let _ = f.seek(SeekFrom::End(-(max_bytes as i64)));
    }
    let mut buf: Vec<u8> = Vec::new();
    if f.read_to_end(&mut buf).is_err() {
        return String::new();
    }
    let text = String::from_utf8_lossy(&buf);
    let mut lines: Vec<&str> = text.lines().collect();
    if seeked && !lines.is_empty() {
        lines.remove(0); // first line is probably cut mid-way
    }
    let start = lines.len().saturating_sub(max_lines);
    lines[start..].join("\n")
}

/// Push an HTML page into the window (data: URL, with direct injection as a
/// fallback) — every startup surface goes through here so nothing can be
/// dropped silently.
fn show_page(app: &tauri::AppHandle, html: &str) {
    let Some(win) = app.get_webview_window("main") else {
        // Window not created yet — the App::run Ready safety net renders
        // failure pages as soon as it exists; nothing is dropped silently.
        return;
    };
    let payload = percent_encode(html);
    let url = format!("data:text/html;charset=utf-8,{payload}");
    let mut shown = false;
    if let Ok(parsed) = tauri::Url::parse(&url) {
        shown = win.navigate(parsed).is_ok();
    }
    if !shown {
        let _ = win.eval(&format!(
            "document.open();document.write(decodeURIComponent('{payload}'));document.close();"
        ));
    }
}

fn starting_page_html() -> String {
    r#"<!doctype html><html><head><meta charset="utf-8"><title>FORGE</title>
<style>body{background:#09090b;color:#e4e4e7;font-family:Segoe UI,system-ui,sans-serif;display:flex;align-items:center;justify-content:center;height:100vh;margin:0}main{max-width:520px;padding:32px;text-align:center}h1{font-size:18px;font-weight:600}p{font-size:13px;line-height:1.7;color:#a1a1aa}.d{display:inline-block;width:14px;height:14px;margin-right:8px;border:2px solid #52525b;border-top-color:#f59e0b;border-radius:50%;animation:sp .8s linear infinite;vertical-align:-2px}@keyframes sp{to{transform:rotate(360deg)}}</style></head>
<body><main>
<h1><span class="d"></span>FORGE is starting</h1>
<p>Waiting for the local runtime to answer — this takes about 1–3 seconds on
first launch (antivirus may need a moment to trust the new files).</p>
<p>If it cannot start, the next screen shows the exact reason and the last
lines of the runtime log.</p>
</main></body></html>"#
    .to_string()
}

fn show_startup_error(app: &tauri::AppHandle, state: &RuntimeState, title: &str, detail: &str) {
    let log = state
        .log_path
        .lock()
        .ok()
        .and_then(|g| g.clone())
        .unwrap_or_else(|| data_dir().join("runtime.log").display().to_string());
    let tail = read_log_tail(&log, 8 * 1024, 40);
    let html = error_page_html(title, detail, &log, &tail);
    show_page(app, &html);
}

#[tauri::command]
fn runtime_status(state: tauri::State<'_, RuntimeState>) -> serde_json::Value {
    // LIVE truth, not a stale flag: the child must still be alive and the
    // port must still answer — otherwise the title-bar chip would keep
    // saying "ok" after the runtime died.
    let exited = child_exited(&state);
    let listening = std::net::TcpStream::connect_timeout(
        &format!("127.0.0.1:{RUNTIME_PORT}").parse().unwrap(),
        Duration::from_millis(300),
    )
    .is_ok();
    let stored_ok = state.health_ok.lock().map(|h| *h).unwrap_or(false);
    let live_ok = stored_ok && exited.is_none() && listening;
    let log = state
        .log_path
        .lock()
        .ok()
        .and_then(|g| g.clone())
        .unwrap_or_else(|| data_dir().join("runtime.log").display().to_string());
    let mut tail = read_log_tail(&log, 4 * 1024, 12);
    if tail.len() > 900 {
        tail = format!("…{}", &tail[tail.len() - 900..]);
    }
    let error = state
        .spawn_error
        .lock()
        .ok()
        .and_then(|e| e.clone())
        .or_else(|| state.startup_error.lock().ok().and_then(|e| e.clone()))
        .or(exited)
        .or_else(|| {
            if stored_ok && !live_ok {
                Some("the runtime is no longer responding (it may have exited)".to_string())
            } else {
                None
            }
        });
    serde_json::json!({
        "spawned": state.pid.lock().map(|p| p.is_some()).unwrap_or(false),
        "pid": state.pid.lock().ok().and_then(|p| *p),
        "error": error,
        "log_path": state.log_path.lock().ok().and_then(|p| p.clone()),
        "log_tail": tail,
        "health_ok": live_ok,
    })
}

#[tauri::command]
fn open_external(url: String) -> Result<(), String> {
    // Allowlist: http(s) only — no file:, no custom schemes (§0 safety).
    if !(url.starts_with("http://") || url.starts_with("https://")) {
        return Err(format!("refusing to open non-http(s) url: {url}"));
    }
    #[cfg(windows)]
    let status = {
        let mut c = Command::new("cmd");
        c.args(["/C", "start", "", &url]);
        no_console(&mut c);
        c.status()
    };
    #[cfg(target_os = "macos")]
    let status = Command::new("open").arg(&url).status();
    #[cfg(all(unix, not(target_os = "macos")))]
    let status = Command::new("xdg-open").arg(&url).status();
    status
        .map_err(|e| e.to_string())?
        .success()
        .then_some(())
        .ok_or_else(|| format!("open failed for {url}"))
}

#[tauri::command]
fn win_minimize(window: WebviewWindow) {
    let _ = window.minimize();
}

#[tauri::command]
fn win_toggle_maximize(window: WebviewWindow) -> bool {
    match window.is_maximized() {
        Ok(true) => {
            let _ = window.unmaximize();
            false
        }
        Ok(false) => {
            let _ = window.maximize();
            true
        }
        Err(_) => false,
    }
}

#[tauri::command]
fn win_close(window: WebviewWindow) {
    let _ = window.close();
}

pub fn run() {
    let app = tauri::Builder::default()
        .manage(RuntimeState::default())
        .invoke_handler(tauri::generate_handler![
            runtime_status,
            open_external,
            win_minimize,
            win_toggle_maximize,
            win_close
        ])
        .setup(|app| {
            let handle = app.handle().clone();
            let state = app.state::<RuntimeState>();

            // 1. Spawn (all output → runtime.log, no console window).
            let spawn_result = spawn_runtime(&handle, &state);
            if let Err(e) = &spawn_result {
                *state.spawn_error.lock().unwrap() = Some(e.clone());
                eprintln!("forge-desktop: failed to start runtime: {e}");
            }

            // 2. Block until the runtime answers — the window must never
            //    paint a connection-refused page when things are fine, and
            //    must show the real reason when they are not.
            if spawn_result.is_ok() {
                match wait_for_health(&handle, &state) {
                    Ok(()) => {
                        *state.health_ok.lock().unwrap() = true;
                        // The window may have tried to load before the runtime
                        // was up (dead page) — navigate NOW, and with the
                        // trailing slash so relative assets resolve under /ui/.
                        if let Some(win) = handle.get_webview_window("main") {
                            if let Ok(u) =
                                tauri::Url::parse(&format!("http://127.0.0.1:{RUNTIME_PORT}/ui/"))
                            {
                                let _ = win.navigate(u);
                            }
                        }
                    }
                    Err(e) => {
                        *state.startup_error.lock().unwrap() = Some(e.clone());
                        show_startup_error(
                            &handle,
                            &state,
                            "the local runtime is not responding",
                            &e,
                        );
                    }
                }
            } else if let Some(e) = state
                .spawn_error
                .lock()
                .map(|g| g.clone())
                .unwrap_or(None)
            {
                show_startup_error(&handle, &state, "could not launch the runtime", &e);
            }
            Ok(())
        })
        .on_window_event(|window, event| {
            if let tauri::WindowEvent::Destroyed = event {
                // Take the whole chain down with the window: runtime kills its
                // bridge child on shutdown; Chrome follows the bridge.
                let handle = window.app_handle().clone();
                let state = handle.state::<RuntimeState>();
                let child = state.child.lock().ok().and_then(|mut slot| slot.take());
                if let Some(mut child) = child {
                    let _ = child.kill();
                }
            }
        })
        .build(tauri::generate_context!())
        .expect("error while building FORGE desktop");
    // Safety net (App::run): if the main window comes up after setup and
    // startup failed, land it on the error page, not on a dead URL.
    app.run(|app, event| {
        if let tauri::RunEvent::Ready = event {
            let state = app.state::<RuntimeState>();
            let spawn_failed = state.spawn_error.lock().map(|g| g.clone()).unwrap_or(None);
            let health_failed = state.startup_error.lock().map(|g| g.clone()).unwrap_or(None);
            if spawn_failed.is_none() && health_failed.is_none() {
                // Healthy: the window may still be sitting on its initial URL
                // (it can be created after setup) — land it on the UI.
                if state.health_ok.lock().map(|h| *h).unwrap_or(false) {
                    if let Some(win) = app.get_webview_window("main") {
                        if let Ok(u) =
                            tauri::Url::parse(&format!("http://127.0.0.1:{RUNTIME_PORT}/ui/"))
                        {
                            let _ = win.navigate(u);
                        }
                    }
                }
                return;
            }
            let title = if spawn_failed.is_some() {
                "could not launch the runtime"
            } else {
                "the local runtime is not responding"
            };
            if let Some(e) = spawn_failed.or(health_failed) {
                show_startup_error(&app.clone(), &state, title, &e);
            }
        }
    });
}
