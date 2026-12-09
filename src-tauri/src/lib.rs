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
const HEALTH_TIMEOUT: Duration = Duration::from_secs(12);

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
fn wait_for_health(port: u16, timeout: Duration) -> Result<(), String> {
    let deadline = Instant::now() + timeout;
    let mut last_err: Option<String> = None;
    loop {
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
        if Instant::now() >= deadline {
            return Err(format!(
                "the runtime did not answer /health within {}s ({})",
                timeout.as_secs(),
                last_err.as_deref().unwrap_or("no attempt yet"),
            ));
        }
        std::thread::sleep(Duration::from_millis(250));
    }
}

/// Spawn `forge-runtime` with an explicit workspace, a log file for all of
/// its output, and the packaged UI directory.
fn spawn_runtime(app: &tauri::AppHandle, state: &RuntimeState) -> Result<(), String> {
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
fn error_page_html(title: &str, detail: &str, log: &str) -> String {
    let esc = |s: &str| {
        s.replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
            .replace('"', "&quot;")
    };
    format!(
        r#"<!doctype html><html><head><meta charset="utf-8"><title>FORGE</title>
<style>body{{background:#09090b;color:#e4e4e7;font-family:Segoe UI,system-ui,sans-serif;display:flex;align-items:center;justify-content:center;height:100vh;margin:0}}main{{max-width:560px;padding:32px}}h1{{font-size:20px;color:#f87171}}p,li{{font-size:13px;line-height:1.6;color:#a1a1aa}}code{{background:#18181b;padding:2px 6px;border-radius:4px;font-size:12px}}.t{{color:#f87171;font-weight:600}}</style></head>
<body><main>
<h1>FORGE could not start</h1>
<p class="t">{title}</p>
<p>{detail}</p>
<ul>
<li>Full log: <code>{log}</code></li>
<li>Reinstalling the setup exe fixes incomplete installs.</li>
<li>If an antivirus quarantined a file, restore it — nothing here phones home.</li>
</ul>
</main></body></html>"#,
        title = esc(title),
        detail = esc(detail),
        log = esc(log),
    )
}

fn show_startup_error(app: &tauri::AppHandle, state: &RuntimeState, title: &str, detail: &str) {
    let log = state
        .log_path
        .lock()
        .ok()
        .and_then(|g| g.clone())
        .unwrap_or_else(|| data_dir().join("runtime.log").display().to_string());
    let html = error_page_html(title, detail, &log);
    let Some(win) = app.get_webview_window("main") else {
        // Window not created yet — the App::run Ready safety net shows this
        // same page as soon as it exists; nothing is dropped silently.
        return;
    };
    let payload = percent_encode(&html);
    let url = format!("data:text/html;charset=utf-8,{payload}");
    let mut shown = false;
    if let Ok(parsed) = tauri::Url::parse(&url) {
        shown = win.navigate(parsed).is_ok();
    }
    if !shown {
        // Host-level navigate refused (some WebView2 builds reject data:):
        // inject the page directly — the diagnostic must always be visible.
        let _ = win.eval(&format!(
            "document.open();document.write(decodeURIComponent('{payload}'));document.close();"
        ));
    }
}

#[tauri::command]
fn runtime_status(state: tauri::State<'_, RuntimeState>) -> serde_json::Value {
    serde_json::json!({
        "spawned": state.pid.lock().map(|p| p.is_some()).unwrap_or(false),
        "pid": state.pid.lock().ok().and_then(|p| *p),
        "error": state
            .spawn_error
            .lock()
            .ok()
            .and_then(|e| e.clone())
            .or_else(|| state.startup_error.lock().ok().and_then(|e| e.clone())),
        "log_path": state.log_path.lock().ok().and_then(|p| p.clone()),
        "health_ok": state.health_ok.lock().map(|h| *h).unwrap_or(false),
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
                match wait_for_health(RUNTIME_PORT, HEALTH_TIMEOUT) {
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
