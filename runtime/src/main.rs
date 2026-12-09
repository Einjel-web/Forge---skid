use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use forge_runtime::config::Config;
use forge_runtime::engine::provider::Bridge;
use forge_runtime::engine::turn::{self, EngineDeps};
use forge_runtime::state::AppState;

#[tokio::main]
async fn main() {
    let config = Config::from_env();
    let port = config.port;
    let bridge_port = config.bridge_port;

    // Repair prompt is sourced from the bridge (single owner of prompt text,
    // §4.4); a bridge that is not up yet falls back to the built-in wording
    // and the first call pauses observably if the bridge never comes up.
    let bridge = Bridge::new(bridge_port);
    let bridge_base = bridge.base.clone();

    // Built-in repair wording first: the HTTP port must open BEFORE anything
    // else — the previous boot-time bridge fetch always burned its full 3 s
    // timeout (the bridge is spawned by us, milliseconds later) and delayed
    // /health for no benefit.
    let deps = Arc::new(EngineDeps {
        bridge,
        checkpoints_root: config.checkpoints_dir(),
        repair_prompt: std::sync::RwLock::new(turn::DEFAULT_REPAIR_PROMPT.to_string()),
    });
    let state = Arc::new(AppState::new(config, deps));

    // Bridge guardian (§2): spawn the managed bridge child, heartbeat 10 s.
    forge_runtime::state::start_bridge_guardian(Arc::clone(&state));

    // Background: refresh the repair prompt as soon as the bridge answers —
    // observably upgrades the wording, never delays startup.
    {
        let state_bg = Arc::clone(&state);
        let base = bridge_base;
        tokio::spawn(async move {
            for _ in 0..90 {
                tokio::time::sleep(Duration::from_secs(1)).await;
                if state_bg.shutting_down.load(std::sync::atomic::Ordering::SeqCst) {
                    return;
                }
                let up = forge_runtime::engine::provider::health(state_bg.config.bridge_port).await;
                if up.is_ok() {
                    if let Some(text) = fetch_repair_prompt(&base).await {
                        *state_bg
                            .deps
                            .repair_prompt
                            .write()
                            .unwrap_or_else(|e| e.into_inner()) = text;
                        state_bg
                            .ring
                            .push("info", "engine", "repair prompt refreshed from bridge");
                        return;
                    }
                }
            }
            state_bg.ring.push(
                "warn",
                "engine",
                "repair prompt: bridge never answered — keeping built-in wording",
            );
        });
    }

    let app = forge_runtime::routes::router(Arc::clone(&state));
    let addr = SocketAddr::from(([0, 0, 0, 0], port));
    let listener = tokio::net::TcpListener::bind(addr).await.unwrap_or_else(|e| {
        eprintln!("forge-runtime: cannot bind {addr}: {e}");
        std::process::exit(1);
    });
    println!("forge-runtime: listening on http://127.0.0.1:{port} (ui at /ui)");

    let shutdown_state = Arc::clone(&state);
    axum::serve(listener, app)
        .with_graceful_shutdown(async move {
            let _ = tokio::signal::ctrl_c().await;
            shutdown_state.shutdown().await;
        })
        .await
        .unwrap_or_else(|e| eprintln!("forge-runtime: server error: {e}"));
}

async fn fetch_repair_prompt(base: &str) -> Option<String> {
    let fut = forge_runtime::http::get(base, "/v1/repair-prompt");
    let result = tokio::time::timeout(Duration::from_secs(3), fut).await.ok()?;
    let (status, body) = result.ok()?;
    if status != 200 {
        return None;
    }
    let v: serde_json::Value = serde_json::from_str(&body).ok()?;
    v.get("text")
        .and_then(|t| t.as_str())
        .map(str::to_string)
}
