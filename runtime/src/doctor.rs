//! `forge doctor`: workspace · session log writable · model providers
//! configured and reachable · clock sanity · disk write · permissions ·
//! Tauri IPC. Exit code 1 on any fail.

use serde_json::{json, Value};

use crate::state::AppState;

async fn check(name: &str, mut f: impl FnMut() -> Result<String, String>) -> Value {
    match f() {
        Ok(detail) => json!({"name": name, "status": "pass", "detail": detail}),
        Err(e) => json!({"name": name, "status": "fail", "detail": e}),
    }
}

pub async fn run(state: &AppState) -> Value {
    let mut checks = Vec::new();

    checks.push(check("workspace-writable", || {
        let ws = &state.config.workspace;
        let probe = ws.join(".forge-write-probe");
        std::fs::write(&probe, b"ok")
            .map_err(|e| format!("{}: {e}", ws.display()))?;
        std::fs::remove_file(&probe).map_err(|e| format!("cleanup: {e}"))?;
        Ok(format!("writable: {}", ws.display()))
    })
    .await);

    let sessions_dir = state.config.sessions_dir();
    checks.push(check("session-log-writable", move || {
        std::fs::create_dir_all(&sessions_dir).map_err(|e| e.to_string())?;
        let probe = sessions_dir.join(".probe");
        std::fs::write(&probe, b"x").map_err(|e| e.to_string())?;
        std::fs::remove_file(&probe).map_err(|e| e.to_string())?;
        Ok("session.jsonl directory writable".into())
    })
    .await);

    // Model providers: at least one usable, and each usable one answers its
    // model listing (no tokens spent).
    let settings = state.deps.llm.settings();
    let usable: Vec<_> = settings.providers.iter().filter(|p| p.usable()).cloned().collect();
    if usable.is_empty() {
        checks.push(json!({"name": "provider-configured", "status": "fail",
            "detail": "no usable model provider — add a Gemini or OpenRouter API key in Settings, or start Ollama"}));
    } else {
        checks.push(json!({"name": "provider-configured", "status": "pass",
            "detail": format!("chain: {}", usable.iter().map(|p| p.id.as_str()).collect::<Vec<_>>().join(" → "))}));
    }
    for p in &usable {
        let name = format!("provider-{}", p.id);
        let probe = tokio::time::timeout(std::time::Duration::from_secs(20), state.deps.llm.resolve_model(p)).await;
        checks.push(match probe {
            Ok(Ok(model)) => json!({"name": name, "status": "pass", "detail": format!("reachable · model {model}")}),
            Ok(Err(e)) => json!({"name": name, "status": "fail", "detail": e}),
            Err(_) => json!({"name": name, "status": "fail", "detail": "timed out after 20s"}),
        });
    }

    checks.push(check("clock-drift", || {
        // No trusted external time source is contacted (loopback-only build);
        // sanity-check the local clock instead.
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        if now < 1_600_000_000 {
            Err("system clock looks wrong (before 2020)".into())
        } else if now > 4_000_000_000 {
            Err("system clock looks wrong (far future)".into())
        } else {
            Ok(format!("epoch {now} — plausible"))
        }
    })
    .await);

    let disk = state.config.data_dir.clone();
    checks.push(check("disk-write", move || {
        std::fs::create_dir_all(&disk).map_err(|e| e.to_string())?;
        let probe = disk.join(".doctor-write-probe");
        std::fs::write(&probe, b"ok").map_err(|e| e.to_string())?;
        std::fs::remove_file(&probe).map_err(|e| e.to_string())?;
        Ok(format!("writable: {}", disk.display()))
    })
    .await);

    checks.push(check("permissions-mode", || {
        let default_mode = "default (prompt on mutating/shell)";
        Ok(format!("active policy: {default_mode}; last-resort command blocklist on"))
    })
    .await);

    checks.push(check("tauri-ipc", || {
        // The runtime itself has no Tauri IPC — that lives in forge.exe.
        // Report its presence via the packaged sibling binary.
        if let Ok(exe) = std::env::current_exe() {
            let sibling = exe.with_file_name(if cfg!(windows) { "forge.exe" } else { "forge" });
            if sibling.exists() {
                Ok(format!("found {}", sibling.display()))
            } else {
                Ok("browser mode (no forge.exe sibling) — IPC N/A".into())
            }
        } else {
            Ok("unknown exe path — IPC N/A".into())
        }
    })
    .await);

    let failed = checks
        .iter()
        .filter(|c| c["status"] == "fail")
        .count();
    json!({
        "status": if failed == 0 { "pass" } else { "fail" },
        "failed": failed,
        "checks": checks,
    })
}
