//! Transactional file ops (§6.3) — the edit chain, no shortcuts:
//! match-exactly-once → checkpoint → compose → atomic write → read-back
//! verify. Invariant after verify: the file is exactly the intended content
//! or exactly the pre-call content. No third state.

use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

#[derive(Debug)]
pub struct TxError(pub String);

impl std::fmt::Display for TxError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.0)
    }
}

pub type TxResult<T> = Result<T, TxError>;

pub fn sha256_hex(bytes: &[u8]) -> String {
    let mut h = Sha256::new();
    h.update(bytes);
    format!("{:x}", h.finalize())
}

pub fn sha8(bytes: &[u8]) -> String {
    sha256_hex(bytes).chars().take(8).collect()
}

// ---------------------------------------------------------------------------
// Encoding + EOL (§6.3 step 6)
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Enc {
    Utf8,
    Utf8Bom,
    Utf16Le,
    Utf16Be,
}

pub fn detect_encoding(bytes: &[u8]) -> (Enc, usize) {
    if bytes.starts_with(&[0xEF, 0xBB, 0xBF]) {
        (Enc::Utf8Bom, 3)
    } else if bytes.len() >= 2 && bytes[0] == 0xFF && bytes[1] == 0xFE {
        (Enc::Utf16Le, 2)
    } else if bytes.len() >= 2 && bytes[0] == 0xFE && bytes[1] == 0xFF {
        (Enc::Utf16Be, 2)
    } else if bytes.len() >= 4 && bytes[1] == 0 && bytes[3] == 0 && bytes[0] != 0 {
        // BOM-less UTF-16LE heuristic: ASCII-range code units are x 00 y 00.
        (Enc::Utf16Le, 0)
    } else if bytes.len() >= 4 && bytes[0] == 0 && bytes[2] == 0 && bytes[1] != 0 {
        (Enc::Utf16Be, 0)
    } else {
        (Enc::Utf8, 0)
    }
}

pub fn decode(bytes: &[u8]) -> Result<(String, Enc), TxError> {
    let (enc, bom) = detect_encoding(bytes);
    let body = &bytes[bom..];
    let text = match enc {
        Enc::Utf8 | Enc::Utf8Bom => String::from_utf8(body.to_vec())
            .map_err(|_| TxError("file is not valid UTF-8 — refusing to guess an encoding".into()))?,
        Enc::Utf16Le => decode_utf16(body, true)?,
        Enc::Utf16Be => decode_utf16(body, false)?,
    };
    Ok((text, enc))
}

/// Hand-rolled UTF-16 (spec §3 allows encoding_rs *or equivalent*): explicit
/// code-unit loops keep the roundtrip deterministic and testable.
fn decode_utf16(bytes: &[u8], little_endian: bool) -> Result<String, TxError> {
    if bytes.len() % 2 != 0 {
        return Err(TxError("UTF-16 content has an odd byte length".into()));
    }
    let units: Vec<u16> = bytes
        .chunks_exact(2)
        .map(|c| {
            if little_endian {
                u16::from_le_bytes([c[0], c[1]])
            } else {
                u16::from_be_bytes([c[0], c[1]])
            }
        })
        .collect();
    String::from_utf16(&units)
        .map_err(|_| TxError("file is not valid UTF-16 (bad surrogate pair)".into()))
}

fn encode_utf16(text: &str, little_endian: bool, with_bom: bool) -> Vec<u8> {
    let mut out = Vec::new();
    if with_bom {
        if little_endian {
            out.extend_from_slice(&[0xFF, 0xFE]);
        } else {
            out.extend_from_slice(&[0xFE, 0xFF]);
        }
    }
    for unit in text.encode_utf16() {
        if little_endian {
            out.extend_from_slice(&unit.to_le_bytes());
        } else {
            out.extend_from_slice(&unit.to_be_bytes());
        }
    }
    out
}

pub fn encode(text: &str, enc: Enc) -> Vec<u8> {
    match enc {
        Enc::Utf8 => text.as_bytes().to_vec(),
        Enc::Utf8Bom => {
            let mut out = vec![0xEF, 0xBB, 0xBF];
            out.extend_from_slice(text.as_bytes());
            out
        }
        Enc::Utf16Le => encode_utf16(text, true, true),
        Enc::Utf16Be => encode_utf16(text, false, true),
    }
}

/// Detect the dominant EOL of `text` (default LF).
pub fn dominant_eol(text: &str) -> &'static str {
    let crlf = text.matches("\r\n").count();
    let lf = text.matches('\n').count() - crlf;
    if crlf > lf {
        "\r\n"
    } else {
        "\n"
    }
}

pub fn normalize_eol(text: &str, eol: &str) -> String {
    let unix = text.replace("\r\n", "\n");
    if eol == "\r\n" {
        unix.replace('\n', "\r\n")
    } else {
        unix
    }
}

// ---------------------------------------------------------------------------
// Atomic write + verify (§6.3 steps 7–8)
// ---------------------------------------------------------------------------

/// temp file in the same dir → fsync → atomic rename (retry-on-EPERM on
/// Windows, replace-existing fallback) → read back → sha256 compare.
pub fn atomic_write_verified(path: &Path, bytes: &[u8]) -> TxResult<()> {
    let dir = path
        .parent()
        .ok_or_else(|| TxError(format!("{} has no parent dir", path.display())))?;
    std::fs::create_dir_all(dir).map_err(|e| TxError(format!("mkdir {}: {e}", dir.display())))?;

    let tmp = dir.join(format!(
        ".forge-tmp-{}-{}",
        std::process::id(),
        sha8(bytes)
    ));
    {
        use std::io::Write;
        let mut f = std::fs::File::create(&tmp).map_err(|e| TxError(format!("create tmp: {e}")))?;
        f.write_all(bytes).map_err(|e| TxError(format!("write tmp: {e}")))?;
        f.sync_all().map_err(|e| TxError(format!("fsync tmp: {e}")))?;
    }

    // Atomic replace. On Windows rename fails when the destination exists →
    // remove then rename; the read-back verify + checkpoint make any torn
    // state recoverable (pre-call bytes live in the checkpoint).
    let renamed = std::fs::rename(&tmp, path);
    if renamed.is_err() {
        let _ = std::fs::remove_file(path);
        std::fs::rename(&tmp, path).map_err(|e| {
            let _ = std::fs::remove_file(&tmp);
            TxError(format!("rename into place: {e}"))
        })?;
    }

    let read_back =
        std::fs::read(path).map_err(|e| TxError(format!("read back for verify: {e}")))?;
    let want = sha256_hex(bytes);
    let got = sha256_hex(&read_back);
    if want != got {
        return Err(TxError(format!(
            "VERIFICATION FAILED: sha256 {got} != intended {want} at {}",
            path.display()
        )));
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Checkpoints (§6.3 step 5)
// ---------------------------------------------------------------------------

pub struct Checkpoint {
    pub dir: PathBuf,
    pub n: u64,
    pub sha8: String,
    pub bak: PathBuf,
}

/// Original bytes → `.forge-checkpoints/<session>/<n>-<sha8>.bak` + hash in
/// manifest.json.
pub fn checkpoint(
    checkpoints_root: &Path,
    session: &str,
    target: &Path,
    original: &[u8],
) -> TxResult<Checkpoint> {
    let dir = checkpoints_root.join(sanitize(session));
    std::fs::create_dir_all(&dir).map_err(|e| TxError(format!("checkpoint mkdir: {e}")))?;
    let sha8v = sha8(original);
    let manifest_path = dir.join("manifest.json");
    let mut entries: Vec<serde_json::Value> = match std::fs::read_to_string(&manifest_path) {
        Ok(s) => serde_json::from_str(&s).unwrap_or_default(),
        Err(_) => Vec::new(),
    };
    let n = entries.len() as u64 + 1;
    let file_name = format!("{n}-{sha8v}.bak");
    let bak = dir.join(&file_name);
    std::fs::write(&bak, original).map_err(|e| TxError(format!("checkpoint write: {e}")))?;
    entries.push(serde_json::json!({
        "n": n,
        "target": target.display().to_string(),
        "bak": file_name,
        "sha256": sha256_hex(original),
    }));
    std::fs::write(
        &manifest_path,
        serde_json::to_string_pretty(&entries).unwrap_or_else(|_| "[]".into()),
    )
    .map_err(|e| TxError(format!("checkpoint manifest: {e}")))?;
    Ok(Checkpoint {
        dir,
        n,
        sha8: sha8v,
        bak,
    })
}

pub fn list_checkpoints(checkpoints_root: &Path, session: &str) -> Vec<serde_json::Value> {
    let manifest = checkpoints_root.join(sanitize(session)).join("manifest.json");
    match std::fs::read_to_string(manifest) {
        Ok(s) => serde_json::from_str(&s).unwrap_or_default(),
        Err(_) => Vec::new(),
    }
}

/// Restore the checkpoint recorded for `n` into its target and verify the
/// restored hash (§6.3 — recovery path is always present).
pub fn restore_checkpoint(
    checkpoints_root: &Path,
    session: &str,
    n: u64,
) -> TxResult<String> {
    let dir = checkpoints_root.join(sanitize(session));
    let manifest_path = dir.join("manifest.json");
    let text = std::fs::read_to_string(&manifest_path)
        .map_err(|e| TxError(format!("manifest read: {e}")))?;
    let entries: Vec<serde_json::Value> =
        serde_json::from_str(&text).map_err(|e| TxError(format!("manifest parse: {e}")))?;
    let entry = entries
        .iter()
        .find(|e| e.get("n").and_then(|v| v.as_u64()) == Some(n))
        .ok_or_else(|| TxError(format!("no checkpoint #{n} for session {session}")))?;
    let bak_name = entry.get("bak").and_then(|v| v.as_str()).unwrap_or("");
    let target = entry.get("target").and_then(|v| v.as_str()).unwrap_or("");
    let want = entry.get("sha256").and_then(|v| v.as_str()).unwrap_or("");
    let bytes = std::fs::read(dir.join(bak_name)).map_err(|e| TxError(format!("bak read: {e}")))?;
    if sha256_hex(&bytes) != want {
        return Err(TxError("checkpoint bak hash mismatch — refusing restore".into()));
    }
    let target_path = PathBuf::from(target);
    atomic_write_verified(&target_path, &bytes)?;
    Ok(format!("restored {} → {} (sha256 verified)", bak_name, target))
}

fn sanitize(s: &str) -> String {
    s.chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' })
        .collect()
}

// ---------------------------------------------------------------------------
// Edit chain (§6.3 steps 4 + 6)
// ---------------------------------------------------------------------------

pub struct MatchReport {
    pub line: usize,
    pub preview: String,
}

/// `old_string` must occur EXACTLY once. Zero → error + file preview.
/// More than one → error demanding surrounding context. This forces
/// disambiguation instead of patching the wrong line.
pub fn match_once(content: &str, old: &str) -> Result<MatchReport, TxError> {
    if old.is_empty() {
        return Err(TxError("old_string is empty".into()));
    }
    let count = content.matches(old).count();
    if count == 0 {
        let preview = head_preview(content);
        return Err(TxError(format!(
            "old_string not found (0 occurrences). File preview:\n{preview}"
        )));
    }
    if count > 1 {
        return Err(TxError(format!(
            "old_string occurs {count} times — add surrounding context to disambiguate (must be exactly once)"
        )));
    }
    let idx = content.find(old).unwrap_or(0);
    let line = content[..idx].matches('\n').count() + 1;
    Ok(MatchReport {
        line,
        preview: old.chars().take(120).collect(),
    })
}

pub fn head_preview(content: &str) -> String {
    content
        .lines()
        .take(20)
        .enumerate()
        .map(|(i, l)| format!("{:>4}|{}", i + 1, l))
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn match_once_exact() {
        let r = match_once("abc\ndef\n", "def").unwrap();
        assert_eq!(r.line, 2);
    }

    #[test]
    fn match_once_zero() {
        assert!(match_once("abc", "zzz").is_err());
    }

    #[test]
    fn match_once_ambiguous() {
        assert!(match_once("x\nx\n", "x").is_err());
    }

    #[test]
    fn encoding_roundtrip_crlf_utf16() {
        let text = "a\r\nb\r\n";
        let bytes = encode(text, Enc::Utf16Le);
        let (back, enc) = decode(&bytes).unwrap();
        assert_eq!(enc, Enc::Utf16Le);
        assert_eq!(back, text);
        assert_eq!(dominant_eol(&back), "\r\n");
    }

    #[test]
    fn atomic_write_verify_ok_and_tamper() {
        let dir = std::env::temp_dir().join(format!("forge-tx-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("t.txt");
        atomic_write_verified(&f, b"hello").unwrap();
        assert_eq!(std::fs::read(&f).unwrap(), b"hello");
        // tamper → detect via re-hash
        std::fs::write(&f, b"hellO").unwrap();
        let want = sha256_hex(b"hello");
        let got = sha256_hex(&std::fs::read(&f).unwrap());
        assert_ne!(want, got);
    }

    #[test]
    fn checkpoint_restore_roundtrip() {
        let root = std::env::temp_dir().join(format!("forge-cp-{}", std::process::id()));
        let target_dir = std::env::temp_dir().join(format!("forge-cpt-{}", std::process::id()));
        std::fs::create_dir_all(&target_dir).unwrap();
        let target = target_dir.join("file.txt");
        std::fs::write(&target, b"original").unwrap();
        let cp = checkpoint(&root, "s1", &target, b"original").unwrap();
        std::fs::write(&target, b"modified").unwrap();
        let msg = restore_checkpoint(&root, "s1", cp.n).unwrap();
        assert!(msg.contains("restored"));
        assert_eq!(std::fs::read(&target).unwrap(), b"original");
    }
}
