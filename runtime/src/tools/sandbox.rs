//! Path containment (§6.4): `resolveInside(wsRoot, requested)`.
//!
//! Realpath the deepest existing ancestor, reconstruct the rest, reject NUL,
//! reject `..` escapes and absolute inputs outside the root, reject symlink
//! escapes. Unit-tested in `cargo test`.

use std::path::{Component, Path, PathBuf};

#[derive(Debug)]
pub enum SandboxError {
    Nul,
    Outside(String),
    Unresolvable(String),
}

impl std::fmt::Display for SandboxError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SandboxError::Nul => write!(f, "path contains NUL"),
            SandboxError::Outside(p) => write!(f, "path escapes workspace root: {p}"),
            SandboxError::Unresolvable(p) => write!(f, "cannot resolve path: {p}"),
        }
    }
}

impl std::error::Error for SandboxError {}

/// Resolve `requested` (relative or absolute) strictly inside `ws_root`.
pub fn resolve_inside(ws_root: &Path, requested: &str) -> Result<PathBuf, SandboxError> {
    if requested.contains('\0') {
        return Err(SandboxError::Nul);
    }
    let raw = Path::new(requested);
    let joined = if raw.is_absolute() {
        raw.to_path_buf()
    } else {
        ws_root.join(raw)
    };

    // Canonicalize the deepest existing ancestor, then re-append the tail.
    let mut existing = joined.clone();
    let mut tail: Vec<std::ffi::OsString> = Vec::new();
    loop {
        match std::fs::canonicalize(&existing) {
            Ok(canon) => {
                let mut full = canon;
                for t in tail.iter().rev() {
                    full.push(t);
                }
                return check_inside(ws_root, &full, requested);
            }
            Err(_) => {
                let Some(name) = existing.file_name() else {
                    return Err(SandboxError::Unresolvable(requested.to_string()));
                };
                tail.push(name.to_os_string());
                if !existing.pop() {
                    return Err(SandboxError::Unresolvable(requested.to_string()));
                }
                if existing.as_os_str().is_empty() {
                    return Err(SandboxError::Unresolvable(requested.to_string()));
                }
            }
        }
    }
}

fn check_inside(ws_root: &Path, full: &Path, requested: &str) -> Result<PathBuf, SandboxError> {
    let real_root = std::fs::canonicalize(ws_root)
        .map_err(|_| SandboxError::Unresolvable(ws_root.display().to_string()))?;
    // Normalize without touching the fs (tail may not exist yet).
    let mut norm = PathBuf::new();
    for c in full.components() {
        match c {
            Component::ParentDir => {
                if !norm.pop() {
                    return Err(SandboxError::Outside(requested.to_string()));
                }
            }
            Component::CurDir => {}
            other => norm.push(other.as_os_str()),
        }
    }
    let rel = norm.strip_prefix(&real_root).map_err(|_| SandboxError::Outside(requested.to_string()))?;
    if rel.components().any(|c| matches!(c, Component::ParentDir)) {
        return Err(SandboxError::Outside(requested.to_string()));
    }
    Ok(norm)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ws() -> PathBuf {
        let d = std::env::temp_dir().join(format!("forge-sb-{}", std::process::id()));
        std::fs::create_dir_all(d.join("sub")).unwrap();
        d
    }

    #[test]
    fn accepts_inside_relative() {
        let root = ws();
        let p = resolve_inside(&root, "sub/file.txt").unwrap();
        assert!(p.starts_with(std::fs::canonicalize(&root).unwrap()));
    }

    #[test]
    fn rejects_escape() {
        let root = ws();
        assert!(resolve_inside(&root, "../../etc/passwd").is_err());
    }

    #[test]
    fn rejects_absolute_outside() {
        let root = ws();
        assert!(resolve_inside(&root, "/etc/passwd").is_err());
    }

    #[test]
    fn accepts_absolute_inside() {
        let root = ws();
        let inside = std::fs::canonicalize(&root).unwrap().join("sub");
        assert!(resolve_inside(&root, &inside.display().to_string()).is_ok());
    }

    #[test]
    fn rejects_nul() {
        let root = ws();
        assert!(resolve_inside(&root, "a\0b").is_err());
    }
}
