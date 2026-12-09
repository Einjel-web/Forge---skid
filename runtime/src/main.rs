use std::net::SocketAddr;
use std::sync::Arc;

use forge_runtime::config::Config;
use forge_runtime::engine::llm::Llm;
use forge_runtime::engine::turn::EngineDeps;
use forge_runtime::state::AppState;

#[tokio::main]
async fn main() {
    let config = Config::from_env();
    let port = config.port;

    let llm = Arc::new(Llm::new(&config.data_dir));
    let deps = Arc::new(EngineDeps {
        llm,
        checkpoints_root: config.checkpoints_dir(),
    });
    let state = Arc::new(AppState::new(config, deps));

    let app = forge_runtime::routes::router(Arc::clone(&state));
    // Loopback only: the API can run commands on this machine, so it must
    // never be reachable from the network.
    let addr = SocketAddr::from(([127, 0, 0, 1], port));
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
