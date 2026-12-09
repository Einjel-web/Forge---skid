//! Diagnostics ring buffer (§9): uncaught errors, long tasks, provider state,
//! UI-copied diagnostics. Always observable — Settings → Diagnostics reads it.

use std::collections::VecDeque;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Clone, Debug, serde::Serialize)]
pub struct Entry {
    pub ts: u64,
    pub level: String,
    pub source: String,
    pub message: String,
}

pub struct Ring {
    inner: Mutex<VecDeque<Entry>>,
    cap: usize,
}

impl Ring {
    pub fn new(cap: usize) -> Self {
        Self {
            inner: Mutex::new(VecDeque::with_capacity(cap)),
            cap,
        }
    }

    pub fn push(&self, level: &str, source: &str, message: impl Into<String>) {
        let ts = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let entry = Entry {
            ts,
            level: level.to_string(),
            source: source.to_string(),
            message: message.into(),
        };
        let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if g.len() >= self.cap {
            g.pop_front();
        }
        g.push_back(entry);
    }

    pub fn entries(&self) -> Vec<Entry> {
        self.inner
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .cloned()
            .collect()
    }

    /// Write a JSON dump of the ring to `dir` (§9 diagnostics artifacts).
    pub fn dump(&self, dir: &std::path::Path) -> std::io::Result<std::path::PathBuf> {
        std::fs::create_dir_all(dir)?;
        let ts = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let path = dir.join(format!("ring-{ts}.json"));
        let json = serde_json::to_string_pretty(&self.entries()).unwrap_or_else(|_| "[]".into());
        std::fs::write(&path, json)?;
        Ok(path)
    }
}
