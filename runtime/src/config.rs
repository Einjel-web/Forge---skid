//! Configuration from environment + flags. Every value has a sane default;
//! nothing is silent — startup prints what it resolved.

use std::path::PathBuf;

#[derive(Clone, Debug)]
pub struct Config {
    /// Runtime HTTP port (§2: 20141).
    pub port: u16,
    /// Bridge HTTP port (§2: 20140).
    pub bridge_port: u16,
    /// Command that starts the bridge child. Default: auto-discover
    /// forge-bridge[.exe] next to this binary, then on PATH.
    pub bridge_cmd: Vec<String>,
    /// External bridge (§2: --bridge-external disables management).
    pub bridge_external: bool,
    /// Workspace root the model may touch (§6.4 containment root).
    pub workspace: PathBuf,
    /// Data dir: sessions, checkpoints, selectors, diagnostics.
    pub data_dir: PathBuf,
    /// Built UI directory (served at /ui).
    pub ui_dir: PathBuf,
}

impl Config {
    pub fn from_env() -> Self {
        let port = env_u16("FORGE_PORT", 20141);
        let bridge_port = env_u16("FORGE_BRIDGE_PORT", 20140);
        let bridge_external = env_flag("FORGE_BRIDGE_EXTERNAL");
        let workspace = std::env::var("FORGE_WORKSPACE")
            .map(PathBuf::from)
            .unwrap_or_else(|_| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));
        let data_dir = std::env::var("FORGE_DATA_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|_| default_data_dir());
        let ui_dir = std::env::var("FORGE_UI_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|_| default_ui_dir());
        let bridge_cmd = match std::env::var("FORGE_BRIDGE_CMD") {
            Ok(v) if !v.trim().is_empty() => v.split_whitespace().map(str::to_string).collect(),
            _ => auto_bridge_cmd(bridge_port),
        };
        let cfg = Self {
            port,
            bridge_port,
            bridge_cmd,
            bridge_external,
            workspace,
            data_dir,
            ui_dir,
        };
        println!(
            "forge-runtime: port={} bridge_port={} external={} workspace={} data={} ui={}",
            cfg.port,
            cfg.bridge_port,
            cfg.bridge_external,
            cfg.workspace.display(),
            cfg.data_dir.display(),
            cfg.ui_dir.display()
        );
        cfg
    }

    pub fn sessions_dir(&self) -> PathBuf {
        self.data_dir.join("sessions")
    }

    pub fn checkpoints_dir(&self) -> PathBuf {
        self.data_dir.join("checkpoints")
    }

    pub fn diagnostics_dir(&self) -> PathBuf {
        self.data_dir.join("diagnostics")
    }

    pub fn selectors_file(&self) -> PathBuf {
        self.data_dir.join("selectors.json")
    }
}

fn env_u16(name: &str, default: u16) -> u16 {
    std::env::var(name)
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(default)
}

fn env_flag(name: &str) -> bool {
    matches!(std::env::var(name).as_deref(), Ok("1") | Ok("true") | Ok("yes"))
}

fn default_data_dir() -> PathBuf {
    if let Ok(d) = std::env::var("FORGE_DATA_DIR") {
        return PathBuf::from(d);
    }
    let base = std::env::var("HOME")
        .map(PathBuf::from)
        .or_else(|_| std::env::var("LOCALAPPDATA").map(PathBuf::from))
        .unwrap_or_else(|_| PathBuf::from("."));
    base.join(".forge")
}

fn default_ui_dir() -> PathBuf {
    // prod: ui next to the binary (packaged); dev: repo ui/dist.
    let exe = std::env::current_exe().ok().and_then(|p| p.parent().map(PathBuf::from));
    if let Some(dir) = exe {
        let candidate = dir.join("ui");
        if candidate.join("index.html").exists() {
            return candidate;
        }
        // repo layout: <root>/runtime/target/[debug|release] → <root>/ui/dist
        if let Some(root) = dir.ancestors().nth(3) {
            let c = root.join("ui").join("dist");
            if c.join("index.html").exists() {
                return c;
            }
        }
    }
    PathBuf::from("ui/dist")
}

/// Auto-discover the packaged bridge child (§2). Observable failure later if
/// missing — /health and doctor report it, never a silent no-op.
fn auto_bridge_cmd(port: u16) -> Vec<String> {
    let names = ["forge-bridge.exe", "forge-bridge"];
    let mut dirs: Vec<PathBuf> = Vec::new();
    if let Ok(exe) = std::env::current_exe() {
        if let Some(d) = exe.parent() {
            dirs.push(d.to_path_buf());
            if let Some(d2) = d.parent() {
                dirs.push(d2.to_path_buf());
            }
        }
    }
    dirs.push(PathBuf::from("."));
    dirs.push(PathBuf::from("arena-bridge").join("dist"));
    for d in &dirs {
        for n in names {
            let p = d.join(n);
            if p.exists() {
                return vec![p.display().to_string(), "serve".into(), "--port".into(), port.to_string()];
            }
        }
    }
    // Fall back to the source-tree dev path (tsx scripts/serve.ts).
    vec!["npx".into(), "tsx".into(), "arena-bridge/scripts/serve.ts".into(), "--port".into(), port.to_string()]
}
