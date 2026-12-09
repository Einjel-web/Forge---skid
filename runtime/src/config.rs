//! Configuration from environment + flags. Every value has a sane default;
//! nothing is silent — startup prints what it resolved.

use std::path::PathBuf;

#[derive(Clone, Debug)]
pub struct Config {
    /// Runtime HTTP port (127.0.0.1 only).
    pub port: u16,
    /// Workspace root the model may touch (§6.4 containment root).
    pub workspace: PathBuf,
    /// Data dir: sessions, checkpoints, provider settings, diagnostics.
    pub data_dir: PathBuf,
    /// Built UI directory (served at /ui).
    pub ui_dir: PathBuf,
}

impl Config {
    pub fn from_env() -> Self {
        let port = env_u16("FORGE_PORT", 20141);
        let workspace = std::env::var("FORGE_WORKSPACE")
            .map(PathBuf::from)
            .unwrap_or_else(|_| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));
        let data_dir = std::env::var("FORGE_DATA_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|_| default_data_dir());
        let ui_dir = std::env::var("FORGE_UI_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|_| default_ui_dir());
        let cfg = Self {
            port,
            workspace,
            data_dir,
            ui_dir,
        };
        println!(
            "forge-runtime: port={} workspace={} data={} ui={}",
            cfg.port,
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
}

fn env_u16(name: &str, default: u16) -> u16 {
    std::env::var(name)
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(default)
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
