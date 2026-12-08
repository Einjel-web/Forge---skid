//! Tool dispatch + strict schema validation (§6.2). 14 tools, four permission
//! classes. Denials are never silent — they return an error result to the
//! model. Validation is schema-strict: unknown keys rejected (§6.3 step 1).

pub mod bash;
pub mod fs_tx;
pub mod sandbox;

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde_json::{json, Map, Value};
use tokio::sync::RwLock;

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct Todo {
    pub content: String,
    pub status: String, // pending | in_progress | completed
    #[serde(default)]
    pub active_form: String,
}

#[derive(Clone)]
pub struct ToolCtx {
    pub workspace: PathBuf,
    pub checkpoints_root: PathBuf,
    pub session_id: String,
    pub todos: Arc<RwLock<Vec<Todo>>>,
}

#[derive(Debug)]
pub struct ExecResult {
    pub ok: bool,
    pub summary: String,
}

impl ExecResult {
    fn ok(summary: impl Into<String>) -> Self {
        Self {
            ok: true,
            summary: summary.into(),
        }
    }
    fn err(summary: impl Into<String>) -> Self {
        Self {
            ok: false,
            summary: summary.into(),
        }
    }
}

// ---------------------------------------------------------------------------
// Strict validation (§6.3 step 1)
// ---------------------------------------------------------------------------

/// (required keys, optional keys) per tool — anything else is rejected.
fn schema(tool: &str) -> Option<(Vec<&'static str>, Vec<&'static str>)> {
    Some(match tool {
        "Read" => (vec!["file_path"], vec!["offset", "limit"]),
        "Write" => (vec!["file_path", "content"], vec![]),
        "Edit" => (vec!["file_path", "old_string", "new_string"], vec![]),
        "MultiEdit" => (vec!["file_path", "edits"], vec![]),
        "Glob" => (vec!["pattern"], vec![]),
        "Grep" => (vec!["pattern"], vec!["path", "glob"]),
        "LS" => (vec![], vec!["path"]),
        "Bash" => (vec!["command"], vec!["timeout"]),
        "TodoWrite" => (vec!["todos"], vec![]),
        "Task" => (vec!["description", "subagent"], vec![]),
        "WebFetch" => (vec!["url"], vec![]),
        "WebSearch" => (vec!["query"], vec![]),
        "NotebookRead" => (vec!["notebook_path"], vec![]),
        "NotebookEdit" => (vec!["notebook_path", "cell_index", "new_source"], vec![]),
        _ => return None,
    })
}

pub fn validate(tool: &str, input: &Value) -> Result<Map<String, Value>, String> {
    let Some((required, optional)) = schema(tool) else {
        return Err(format!("unknown tool: {tool}"));
    };
    let obj = input
        .as_object()
        .ok_or_else(|| format!("{tool}: input must be a JSON object"))?;
    for k in obj.keys() {
        if !required.contains(&k.as_str()) && !optional.contains(&k.as_str()) {
            return Err(format!("{tool}: unknown key '{k}'"));
        }
    }
    for r in &required {
        if !obj.contains_key(*r) {
            return Err(format!("{tool}: missing required key '{r}'"));
        }
    }
    // Type checks: keys that must be strings are enforced as strings; numeric
    // knobs as numbers; collections as arrays. Anything else is rejected.
    const STRING_KEYS: [&str; 14] = [
        "file_path", "content", "old_string", "new_string", "pattern", "path", "glob",
        "command", "url", "query", "description", "subagent", "notebook_path", "new_source",
    ];
    for (k, v) in obj {
        let ok = if STRING_KEYS.contains(&k.as_str()) {
            v.is_string()
        } else if matches!(k.as_str(), "offset" | "limit" | "timeout" | "cell_index") {
            v.is_u64() || v.is_i64() || v.is_f64()
        } else if matches!(k.as_str(), "edits" | "todos") {
            v.is_array()
        } else {
            // Unknown-to-this-list keys were already rejected above.
            v.is_string() || v.is_number()
        };
        if !ok {
            return Err(format!("{tool}: key '{k}' has the wrong type"));
        }
    }
    if tool == "Task" {
        let sub = obj.get("subagent").and_then(|v| v.as_str()).unwrap_or("");
        if sub != "general-purpose" && sub != "explore" {
            return Err("Task: subagent must be 'general-purpose' or 'explore'".into());
        }
    }
    if tool == "MultiEdit" {
        let edits = obj.get("edits").and_then(|v| v.as_array()).unwrap();
        if edits.is_empty() {
            return Err("MultiEdit: edits must not be empty".into());
        }
        for (i, e) in edits.iter().enumerate() {
            let eo = e.as_object().ok_or_else(|| format!("MultiEdit: edits[{i}] must be an object"))?;
            if !eo.contains_key("old_string") || !eo.contains_key("new_string") {
                return Err(format!("MultiEdit: edits[{i}] needs old_string and new_string"));
            }
            for k in eo.keys() {
                if k != "old_string" && k != "new_string" {
                    return Err(format!("MultiEdit: edits[{i}] unknown key '{k}'"));
                }
            }
        }
    }
    Ok(obj.clone())
}

// ---------------------------------------------------------------------------
// Dispatch
// ---------------------------------------------------------------------------

pub async fn execute(tool: &str, input: &Map<String, Value>, ctx: &ToolCtx) -> ExecResult {
    let r = match tool {
        "Read" => read_tool(input, ctx).await,
        "Write" => write_tool(input, ctx),
        "Edit" => edit_tool(input, ctx),
        "MultiEdit" => multi_edit_tool(input, ctx),
        "Glob" => glob_tool(input, ctx),
        "Grep" => grep_tool(input, ctx),
        "LS" => ls_tool(input, ctx),
        "Bash" => bash_tool(input, ctx).await,
        "TodoWrite" => todo_write(input, ctx).await,
        "WebFetch" => web_fetch(input).await,
        "WebSearch" => Err(
            "WebSearch: no search backend is configured in this build — use WebFetch on a known URL or local tools"
                .to_string(),
        ),
        "NotebookRead" => notebook_read(input, ctx),
        "NotebookEdit" => notebook_edit(input, ctx),
        // Task (subagents) is intercepted by the engine loop before dispatch;
        // reaching here is a bug and must be observable, not silent.
        "Task" => Err("Task: subagent dispatch belongs to the engine loop".to_string()),
        _ => Err(format!("unknown tool: {tool}")),
    };
    match r {
        Ok(s) => ExecResult::ok(s),
        Err(e) => ExecResult::err(e),
    }
}

fn contained(workspace: &Path, raw: &str) -> Result<PathBuf, String> {
    sandbox::resolve_inside(workspace, raw).map_err(|e| e.to_string())
}

fn read_sandboxed(ctx: &ToolCtx, raw: &str) -> Result<(PathBuf, String), String> {
    let p = contained(&ctx.workspace, raw)?;
    let bytes = std::fs::read(&p).map_err(|e| format!("read {}: {e}", p.display()))?;
    let (text, _) = fs_tx::decode(&bytes).map_err(|e| e.0)?;
    Ok((p, text))
}

async fn read_tool(input: &Map<String, Value>, ctx: &ToolCtx) -> Result<String, String> {
    let path = input.get("file_path").and_then(|v| v.as_str()).unwrap_or("");
    let (_, text) = read_sandboxed(ctx, path)?;
    let offset = input.get("offset").and_then(|v| v.as_u64()).unwrap_or(1).max(1) as usize;
    let limit = input
        .get("limit")
        .and_then(|v| v.as_u64())
        .unwrap_or(2000)
        .clamp(1, 100_000) as usize;
    let lines: Vec<&str> = text.split('\n').collect();
    let end = (offset - 1 + limit).min(lines.len());
    let mut out = String::new();
    for (i, line) in lines[(offset - 1).min(lines.len())..end].iter().enumerate() {
        out.push_str(&format!("{:>6}\t{}\n", offset + i, line.trim_end_matches('\r')));
    }
    if out.is_empty() {
        out.push_str("(empty file or offset past end)\n");
    }
    Ok(out)
}

fn write_tool(input: &Map<String, Value>, ctx: &ToolCtx) -> Result<String, String> {
    let path = input.get("file_path").and_then(|v| v.as_str()).unwrap_or("");
    let content = input.get("content").and_then(|v| v.as_str()).unwrap_or("");
    let p = contained(&ctx.workspace, path)?;
    // Preserve encoding + EOL of an existing file; UTF-8 + LF for new files.
    let (enc, eol) = match std::fs::read(&p) {
        Ok(old) => {
            let (text, enc) = fs_tx::decode(&old).map_err(|e| e.0)?;
            let eol = fs_tx::dominant_eol(&text);
            fs_tx::checkpoint(&ctx.checkpoints_root, &ctx.session_id, &p, &old)
                .map_err(|e| e.0)?;
            (enc, eol.to_string())
        }
        Err(_) => (fs_tx::Enc::Utf8, "\n".to_string()),
    };
    let normalized = fs_tx::normalize_eol(content, &eol);
    let bytes = fs_tx::encode(&normalized, enc);
    fs_tx::atomic_write_verified(&p, &bytes).map_err(|e| e.0)?;
    Ok(format!(
        "wrote {} ({} bytes, verified)",
        p.display(),
        bytes.len()
    ))
}

fn edit_tool(input: &Map<String, Value>, ctx: &ToolCtx) -> Result<String, String> {
    let path = input.get("file_path").and_then(|v| v.as_str()).unwrap_or("");
    let old = input.get("old_string").and_then(|v| v.as_str()).unwrap_or("");
    let new = input.get("new_string").and_then(|v| v.as_str()).unwrap_or("");
    let p = contained(&ctx.workspace, path)?;
    let original = std::fs::read(&p).map_err(|e| format!("read {}: {e}", p.display()))?;
    let (text, enc) = fs_tx::decode(&original).map_err(|e| e.0)?;
    let eol = fs_tx::dominant_eol(&text).to_string();
    let old_n = fs_tx::normalize_eol(old, &eol);
    let new_n = fs_tx::normalize_eol(new, &eol);
    let report = fs_tx::match_once(&text, &old_n).map_err(|e| e.0)?;
    fs_tx::checkpoint(&ctx.checkpoints_root, &ctx.session_id, &p, &original).map_err(|e| e.0)?;
    let composed = text.replacen(&old_n, &new_n, 1);
    let lines_changed = old_n.matches('\n').count().max(1) + 1;
    let bytes = fs_tx::encode(&composed, enc);
    fs_tx::atomic_write_verified(&p, &bytes).map_err(|e| e.0)?;
    Ok(format!(
        "{lines_changed} lines changed at {}:{}",
        p.display(),
        report.line
    ))
}

fn multi_edit_tool(input: &Map<String, Value>, ctx: &ToolCtx) -> Result<String, String> {
    let path = input.get("file_path").and_then(|v| v.as_str()).unwrap_or("");
    let edits = input.get("edits").and_then(|v| v.as_array()).unwrap();
    let p = contained(&ctx.workspace, path)?;
    let original = std::fs::read(&p).map_err(|e| format!("read {}: {e}", p.display()))?;
    let (mut text, enc) = fs_tx::decode(&original).map_err(|e| e.0)?;
    let eol = fs_tx::dominant_eol(&text).to_string();
    fs_tx::checkpoint(&ctx.checkpoints_root, &ctx.session_id, &p, &original).map_err(|e| e.0)?;
    let mut changed_lines = 0usize;
    for (i, e) in edits.iter().enumerate() {
        let old = fs_tx::normalize_eol(e.get("old_string").and_then(|v| v.as_str()).unwrap_or(""), &eol);
        let new = fs_tx::normalize_eol(e.get("new_string").and_then(|v| v.as_str()).unwrap_or(""), &eol);
        fs_tx::match_once(&text, &old)
            .map_err(|r| format!("edits[{i}]: {}", r.0))?;
        text = text.replacen(&old, &new, 1);
        changed_lines += old.matches('\n').count().max(1);
    }
    let bytes = fs_tx::encode(&text, enc);
    fs_tx::atomic_write_verified(&p, &bytes).map_err(|e| e.0)?;
    Ok(format!(
        "{} edits applied, {changed_lines} lines changed at {} (single verified write)",
        edits.len(),
        p.display()
    ))
}

fn glob_tool(input: &Map<String, Value>, ctx: &ToolCtx) -> Result<String, String> {
    let pattern = input.get("pattern").and_then(|v| v.as_str()).unwrap_or("");
    let glob = globset::Glob::new(pattern)
        .map_err(|e| format!("bad glob '{pattern}': {e}"))?
        .compile_matcher();
    let mut hits: Vec<String> = Vec::new();
    for entry in ignore::WalkBuilder::new(&ctx.workspace)
        .hidden(false)
        .git_ignore(true)
        .build()
        .flatten()
    {
        if !entry.file_type().map(|t| t.is_file()).unwrap_or(false) {
            continue;
        }
        let rel = entry
            .path()
            .strip_prefix(&ctx.workspace)
            .unwrap_or(entry.path())
            .display()
            .to_string();
        if glob.is_match(&rel) {
            hits.push(rel);
            if hits.len() >= 500 {
                break;
            }
        }
    }
    hits.sort();
    if hits.is_empty() {
        Ok(format!("no files match '{pattern}'"))
    } else {
        Ok(hits.join("\n"))
    }
}

fn grep_tool(input: &Map<String, Value>, ctx: &ToolCtx) -> Result<String, String> {
    let pattern = input.get("pattern").and_then(|v| v.as_str()).unwrap_or("");
    let re = regex::RegexBuilder::new(pattern)
        .case_insensitive(false)
        .build()
        .map_err(|e| format!("bad regex '{pattern}': {e}"))?;
    let root_raw = input.get("path").and_then(|v| v.as_str()).unwrap_or("");
    let root = if root_raw.is_empty() {
        ctx.workspace.clone()
    } else {
        contained(&ctx.workspace, root_raw)?
    };
    let file_glob = input.get("glob").and_then(|v| v.as_str()).unwrap_or("");
    let matcher = if file_glob.is_empty() {
        None
    } else {
        Some(
            globset::Glob::new(file_glob)
                .map_err(|e| format!("bad glob '{file_glob}': {e}"))?
                .compile_matcher(),
        )
    };
    let mut out: Vec<String> = Vec::new();
    'walk: for entry in ignore::WalkBuilder::new(&root)
        .hidden(false)
        .git_ignore(true)
        .build()
        .flatten()
    {
        if !entry.file_type().map(|t| t.is_file()).unwrap_or(false) {
            continue;
        }
        let rel = entry
            .path()
            .strip_prefix(&ctx.workspace)
            .unwrap_or(entry.path())
            .display()
            .to_string();
        if let Some(m) = &matcher {
            if !m.is_match(&rel) {
                continue;
            }
        }
        let Ok(bytes) = std::fs::read(entry.path()) else { continue };
        if bytes.len() > 2_000_000 || bytes.contains(&0) {
            continue; // binary
        }
        let text = String::from_utf8_lossy(&bytes);
        for (i, line) in text.lines().enumerate() {
            if re.is_match(line) {
                out.push(format!("{rel}:{}:{}", i + 1, line.trim().chars().take(300).collect::<String>()));
                if out.len() >= 500 {
                    break 'walk;
                }
            }
        }
    }
    if out.is_empty() {
        Ok(format!("no matches for /{pattern}/"))
    } else {
        Ok(out.join("\n"))
    }
}

fn ls_tool(input: &Map<String, Value>, ctx: &ToolCtx) -> Result<String, String> {
    let raw = input.get("path").and_then(|v| v.as_str()).unwrap_or("");
    let dir = if raw.is_empty() {
        ctx.workspace.clone()
    } else {
        contained(&ctx.workspace, raw)?
    };
    let rd = std::fs::read_dir(&dir).map_err(|e| format!("ls {}: {e}", dir.display()))?;
    let mut names: Vec<String> = Vec::new();
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().to_string();
        let is_dir = e.file_type().map(|t| t.is_dir()).unwrap_or(false);
        names.push(if is_dir { format!("{name}/") } else { name });
        if names.len() >= 1000 {
            break;
        }
    }
    names.sort();
    Ok(names.join("\n"))
}

async fn bash_tool(input: &Map<String, Value>, ctx: &ToolCtx) -> Result<String, String> {
    let command = input.get("command").and_then(|v| v.as_str()).unwrap_or("");
    let timeout = input.get("timeout").and_then(|v| v.as_u64()).unwrap_or(120);
    let out = bash::run(command, timeout, &ctx.workspace).await;
    let mut s = String::new();
    if !out.stdout.is_empty() {
        s.push_str("stdout:\n");
        s.push_str(&cap(&out.stdout, 40_000));
        s.push('\n');
    }
    if !out.stderr.is_empty() {
        s.push_str("stderr:\n");
        s.push_str(&cap(&out.stderr, 20_000));
        s.push('\n');
    }
    if out.timed_out {
        s.push_str(&format!("TIMEOUT after {timeout}s — process tree killed\n"));
    }
    match out.code {
        Some(0) if !out.timed_out => Ok(if s.is_empty() { "(no output)".into() } else { s }),
        code => Err(format!(
            "exit code {code:?}{}",
            if s.is_empty() { String::new() } else { format!("\n{s}") }
        )),
    }
}

fn cap(s: &str, n: usize) -> String {
    if s.len() <= n {
        s.to_string()
    } else {
        format!("{}…(truncated, {} bytes total)", &s[..n], s.len())
    }
}

async fn todo_write(input: &Map<String, Value>, ctx: &ToolCtx) -> Result<String, String> {
    let arr = input.get("todos").and_then(|v| v.as_array()).unwrap();
    let mut todos = Vec::new();
    for t in arr {
        let o = t.as_object().ok_or("TodoWrite: each todo must be an object")?;
        let content = o.get("content").and_then(|v| v.as_str()).unwrap_or("").to_string();
        let status = o.get("status").and_then(|v| v.as_str()).unwrap_or("pending").to_string();
        if !["pending", "in_progress", "completed"].contains(&status.as_str()) {
            return Err(format!("TodoWrite: bad status '{status}'"));
        }
        todos.push(Todo {
            content,
            status,
            active_form: o.get("activeForm").and_then(|v| v.as_str()).unwrap_or("").to_string(),
        });
    }
    let count = todos.len();
    *ctx.todos.write().await = todos;
    Ok(format!("{count} todos recorded"))
}

fn notebook_read(input: &Map<String, Value>, ctx: &ToolCtx) -> Result<String, String> {
    let path = input.get("notebook_path").and_then(|v| v.as_str()).unwrap_or("");
    let (_, text) = read_sandboxed(ctx, path)?;
    let nb: Value = serde_json::from_str(&text).map_err(|e| format!("invalid notebook JSON: {e}"))?;
    let cells = nb.get("cells").and_then(|c| c.as_array()).ok_or("notebook has no cells array")?;
    let mut out = String::new();
    for (i, cell) in cells.iter().enumerate() {
        let ty = cell.get("cell_type").and_then(|v| v.as_str()).unwrap_or("?");
        out.push_str(&format!("--- cell {i} ({ty}) ---\n"));
        if let Some(src) = cell.get("source").and_then(|v| v.as_array()) {
            for line in src {
                out.push_str(line.as_str().unwrap_or(""));
            }
            out.push('\n');
        } else if let Some(src) = cell.get("source").and_then(|v| v.as_str()) {
            out.push_str(src);
            out.push('\n');
        }
    }
    Ok(out)
}

fn notebook_edit(input: &Map<String, Value>, ctx: &ToolCtx) -> Result<String, String> {
    let path = input.get("notebook_path").and_then(|v| v.as_str()).unwrap_or("");
    let idx = input.get("cell_index").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
    let new_source = input.get("new_source").and_then(|v| v.as_str()).unwrap_or("");
    let p = contained(&ctx.workspace, path)?;
    let original = std::fs::read(&p).map_err(|e| format!("read {}: {e}", p.display()))?;
    let (text, enc) = fs_tx::decode(&original).map_err(|e| e.0)?;
    let mut nb: Value =
        serde_json::from_str(&text).map_err(|e| format!("invalid notebook JSON: {e}"))?;
    let cells = nb
        .get_mut("cells")
        .and_then(|c| c.as_array_mut())
        .ok_or("notebook has no cells array")?;
    if idx > cells.len() {
        return Err(format!("cell_index {idx} out of range (notebook has {} cells)", cells.len()));
    }
    fs_tx::checkpoint(&ctx.checkpoints_root, &ctx.session_id, &p, &original).map_err(|e| e.0)?;
    let source_lines: Vec<String> = new_source.split('\n').map(|l| format!("{l}\n")).collect();
    let mut source_lines = source_lines;
    if let Some(last) = source_lines.last_mut() {
        if last.ends_with('\n') {
            last.pop();
        }
    }
    if idx == cells.len() {
        cells.push(json!({"cell_type": "code", "metadata": {}, "source": source_lines, "outputs": [], "execution_count": null}));
    } else {
        cells[idx]["source"] = json!(source_lines);
    }
    let composed = serde_json::to_string_pretty(&nb).map_err(|e| e.to_string())? + "\n";
    let bytes = fs_tx::encode(&composed, enc);
    fs_tx::atomic_write_verified(&p, &bytes).map_err(|e| e.0)?;
    Ok(format!("cell {idx} updated in {}", p.display()))
}

async fn web_fetch(input: &Map<String, Value>) -> Result<String, String> {
    let url = input.get("url").and_then(|v| v.as_str()).unwrap_or("");
    let rest = url
        .strip_prefix("http://")
        .ok_or_else(|| {
            "WebFetch: only http:// URLs are supported by this build (no TLS bundled) — https targets return an explicit error rather than a silent downgrade"
                .to_string()
        })?;
    let (hostport, path) = match rest.find('/') {
        Some(i) => (rest[..i].to_string(), rest[i..].to_string()),
        None => (rest.to_string(), "/".to_string()),
    };
    let (host, port) = match hostport.rsplit_once(':') {
        Some((h, p)) if p.chars().all(|c| c.is_ascii_digit()) => (h.to_string(), p.parse::<u16>().unwrap_or(80)),
        _ => (hostport.clone(), 80u16),
    };
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let mut stream = tokio::net::TcpStream::connect((host.as_str(), port))
        .await
        .map_err(|e| format!("connect {host}:{port}: {e}"))?;
    let req = format!("GET {path} HTTP/1.1\r\nHost: {hostport}\r\nUser-Agent: forge-runtime/1\r\nConnection: close\r\nAccept: */*\r\n\r\n");
    stream
        .write_all(req.as_bytes())
        .await
        .map_err(|e| format!("write: {e}"))?;
    let mut buf = Vec::new();
    tokio::time::timeout(std::time::Duration::from_secs(20), stream.read_to_end(&mut buf))
        .await
        .map_err(|_| "WebFetch: timed out after 20s".to_string())?
        .map_err(|e| format!("read: {e}"))?;
    if buf.len() > 500_000 {
        buf.truncate(500_000);
    }
    let text = String::from_utf8_lossy(&buf);
    let body = text.split_once("\r\n\r\n").map(|(_, b)| b).unwrap_or(&text);
    let plain = strip_tags(body);
    Ok(cap(&plain, 50_000))
}

fn strip_tags(html: &str) -> String {
    let mut out = String::with_capacity(html.len());
    let mut in_tag = false;
    let mut skip = 0usize; // inside script/style
    for c in html.chars() {
        match c {
            '<' => {
                if skip == 0 {
                    in_tag = true;
                }
                out.push(' ');
            }
            '>' => {
                in_tag = false;
                out.push(' ');
            }
            _ => {
                if !in_tag {
                    let low = out.to_ascii_lowercase();
                    if skip == 0 && (low.ends_with("<script") || low.ends_with("<style")) {
                        skip = 1;
                    }
                    if skip > 0 {
                        if low.ends_with("</script") || low.ends_with("</style") {
                            skip = 0;
                        }
                        continue;
                    }
                    out.push(c);
                }
            }
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Permission classes (§6.2) — used by the engine's permission gate.
pub fn class_of(tool: &str) -> &'static str {
    match tool {
        "Read" | "Glob" | "Grep" | "LS" | "NotebookRead" => "read-only",
        "Write" | "Edit" | "MultiEdit" | "NotebookEdit" => "mutating",
        "Bash" | "WebFetch" | "WebSearch" => "shell/network",
        "TodoWrite" | "Task" => "session/meta",
        _ => "unknown",
    }
}

/// Catastrophic blocklist (§6.2 bypassPermissions floor). Never bypassed.
pub fn catastrophic(command: &str) -> bool {
    let c = command.to_lowercase();
    let patterns = [
        "rm -rf /",
        "rm -fr /",
        "mkfs",
        "del /f /s /q c:\\",
        "format c:",
        "format c",
        ":(){",
        "fork bomb",
    ];
    patterns.iter().any(|p| c.contains(p))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_and_rejects_unknown_keys() {
        let ok = json!({"file_path": "a.txt", "offset": 1});
        assert!(validate("Read", &ok).is_ok());
        let bad = json!({"file_path": "a.txt", "extra": 1});
        assert!(validate("Read", &bad).is_err());
        let missing = json!({"offset": 1});
        assert!(validate("Read", &missing).is_err());
    }

    #[test]
    fn task_subagent_enum() {
        assert!(validate("Task", &json!({"description": "x", "subagent": "explore"})).is_ok());
        assert!(validate("Task", &json!({"description": "x", "subagent": "nope"})).is_err());
    }

    #[test]
    fn catastrophic_blocklist() {
        assert!(catastrophic("rm -rf / --no-preserve-root"));
        assert!(catastrophic("mkfs.ext4 /dev/sda1"));
        assert!(!catastrophic("rm -rf ./build"));
    }

    #[test]
    fn strip_tags_basic() {
        assert_eq!(strip_tags("<p>hi <b>there</b></p>"), "hi there");
    }
}
