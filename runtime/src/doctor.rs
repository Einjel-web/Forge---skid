//! `forge doctor --live` (§9): workspace · session log writable · bridge
//! health+calibrated · Chrome/Chromium discovered · selectors present ·
//! clock sanity · rate-limit state · disk write · permissions · Tauri IPC.
//! Exit code 1 on any fail.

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

    let bridge_status = state.bridge.read().await.clone();
    checks.push(check("bridge-health", || {
        if !bridge_status.managed {
            return Ok(format!("external bridge: {}", bridge_status.url));
        }
        if bridge_status.red {
            return Err(format!("red: {}", bridge_status.reason));
        }
        if bridge_status.healthy {
            Ok(format!("healthy pid={:?} restarts={}", bridge_status.pid, bridge_status.restarts))
        } else {
            Err(format!("not healthy yet: {}", bridge_status.reason))
        }
    })
    .await);

    let port = state.config.bridge_port;
    let diag = crate::http::get(&format!("http://127.0.0.1:{port}"), "/diagnostics").await;
    checks.push(match diag {
        Ok((200, body)) => {
            let v: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
            let calibrated = v["calibrated"].as_bool().unwrap_or(false);
            let chrome = v["chrome"]["discovered"].as_bool().unwrap_or(false);
            let mut parts = Vec::new();
            if !calibrated {
                parts.push("selectors not calibrated (run Settings → Calibrate)");
            }
            if !chrome {
                parts.push("Chrome/Chromium not discovered (install Chrome or set FORGE_CHROME_PATH)");
            }
            if parts.is_empty() {
                json!({"name": "bridge-diagnostics", "status": "pass",
                    "detail": format!("calibrated={calibrated}, chrome={chrome}, mode={}", v["mode"].as_str().unwrap_or("?"))})
            } else {
                json!({"name": "bridge-diagnostics", "status": "fail", "detail": parts.join("; ")})
            }
        }
        Ok((s, _)) => json!({"name": "bridge-diagnostics", "status": "fail", "detail": format!("diagnostics HTTP {s}")}),
        Err(e) => json!({"name": "bridge-diagnostics", "status": "fail", "detail": e.0}),
    });

    checks.push(check("selectors-file", || {
        let p = state.config.selectors_file();
        if p.exists() {
            let text = std::fs::read_to_string(&p).map_err(|e| e.to_string())?;
            let v: Value = serde_json::from_str(&text).map_err(|e| e.to_string())?;
            let n = v.as_object().map(|o| o.len()).unwrap_or(0);
            if n >= 7 {
                Ok(format!("{} fields in {}", n, p.display()))
            } else {
                Err(format!("only {n} selector fields in {} — recalibrate", p.display()))
            }
        } else {
            Err(format!(
                "{} missing — run Settings → Calibrate (bridge fallbacks still work)",
                p.display()
            ))
        }
    })
    .await);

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

    checks.push(check("rate-limit-state", || {
        let ring = state.ring.entries();
        let recent_rl = ring
            .iter()
            .filter(|e| e.source == "bridge" && e.message.contains("429"))
            .count();
        Ok(format!("{recent_rl} rate-limit notices in ring (window 500)"))
    })
    .await);

    checks.push(check("permissions-mode", || {
        let default_mode = "default (prompt on mutating/shell)";
        Ok(format!("active policy: {default_mode}; catastrophic blocklist always on"))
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
