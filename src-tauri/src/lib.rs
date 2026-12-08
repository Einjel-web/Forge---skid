//! FORGE desktop shell (§7): frameless window, window controls via Tauri
//! commands, spawns `forge-runtime` (which manages the bridge child and
//! serves the UI). Exits cleanly: killing the runtime takes the bridge and
//! Chrome with it — sessions are on disk, nothing is lost (§6.6).

use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::Mutex;

use tauri::{Manager, WebviewWindow};

pub struct RuntimeState {
    child: Mutex<Option<Child>>,
    spawn_error: Mutex<Option<String>>,
    pid: Mutex<Option<u32>>,
}

impl Default for RuntimeState {
    fn default() -> Self {
        Self {
            child: Mutex::new(None),
            spawn_error: Mutex::new(None),
            pid: Mutex::new(None),
        }
    }
}

fn home_dir() -> PathBuf {
    std::env::var("HOME")
        .or_else(|_| std::env::var("USERPROFILE"))
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from("."))
}

/// Spawn `forge-runtime` with an explicit workspace (user Documents, never
/// Program Files) and the packaged UI directory.
fn spawn_runtime(app: &tauri::AppHandle, state: &RuntimeState) -> Result<(), String> {
    let res = app.path().resource_dir().map_err(|e| e.to_string())?;
    let exe_name = if cfg!(windows) {
        "forge-runtime.exe"
    } else {
        "forge-runtime"
    };
    let packaged = res.join(exe_name);
    let exe = if packaged.exists() {
        packaged
    } else {
        // dev (`cargo tauri dev`): the runtime lives in the workspace target dir
        std::env::current_exe().map_err(|e| e.to_string())?
    };

    let workspace = home_dir().join("Documents").join("Forge");
    let _ = std::fs::create_dir_all(&workspace);

    let mut cmd = Command::new(&exe);
    cmd.current_dir(&workspace)
        .env("FORGE_WORKSPACE", &workspace)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .stdin(Stdio::null());
    // Packaged UI sits beside the runtime; dev falls back to repo ui/dist
    // (runtime's own discovery).
    for candidate in ["ui-dist", "ui"] {
        let p = res.join(candidate);
        if p.join("index.html").exists() {
            cmd.env("FORGE_UI_DIR", &p);
            break;
        }
    }
    let mut child = cmd.spawn().map_err(|e| format!("spawn {exe:?}: {e}"))?;
    let pid = child.id();
    *state.child.lock().unwrap() = Some(child);
    *state.pid.lock().unwrap() = Some(pid);
    Ok(())
}

#[tauri::command]
fn runtime_status(state: tauri::State<'_, RuntimeState>) -> serde_json::Value {
    serde_json::json!({
        "spawned": state.pid.lock().map(|p| p.is_some()).unwrap_or(false),
        "pid": state.pid.lock().ok().and_then(|p| *p),
        "error": state.spawn_error.lock().ok().and_then(|e| e.clone()),
    })
}

#[tauri::command]
fn open_external(url: String) -> Result<(), String> {
    // Allowlist: http(s) only — no file:, no custom schemes (§0 safety).
    if !(url.starts_with("http://") || url.starts_with("https://")) {
        return Err(format!("refusing to open non-http(s) url: {url}"));
    }
    #[cfg(windows)]
    let status = std::process::Command::new("cmd")
        .args(["/C", "start", "", &url])
        .status();
    #[cfg(target_os = "macos")]
    let status = std::process::Command::new("open").arg(&url).status();
    #[cfg(all(unix, not(target_os = "macos")))]
    let status = std::process::Command::new("xdg-open").arg(&url).status();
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
    tauri::Builder::default()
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
            if let Err(e) = spawn_runtime(&handle, &state) {
                *state.spawn_error.lock().unwrap() = Some(e.clone());
                eprintln!("forge-desktop: failed to start runtime: {e}");
            }
            Ok(())
        })
        .on_window_event(|window, event| {
            if let tauri::WindowEvent::Destroyed = event {
                // Take the whole chain down with the window: runtime kills its
                // bridge child on shutdown; Chrome follows the bridge.
                let handle = window.app_handle().clone();
                let state = handle.state::<RuntimeState>();
                let child = state
                    .child
                    .lock()
                    .ok()
                    .and_then(|mut slot| slot.take());
                if let Some(mut child) = child {
                    let _ = child.kill();
                }
            }
        })
        .run(tauri::generate_context!())
        .expect("error while running FORGE desktop");
}
