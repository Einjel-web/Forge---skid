//! Local planner fallback — "the alternative for Forge is the local AI will
//! do the local jobs" (stated requirement, v1.0.4 + v1.0.5 field reports).
//!
//! When the LMArena bridge is unavailable, the engine turns to a REAL local
//! OpenAI-compatible server instead of dead-ending the task:
//!   1. `FORGE_LOCAL_PLANNER_URL` + `FORGE_LOCAL_PLANNER_MODEL` (explicit), or
//!   2. auto-detect a running local server:
//!      - Ollama        `127.0.0.1:11434/api/tags`   (model id from response)
//!      - LM Studio     `127.0.0.1:1234/v1/models`
//!      - llama.cpp     `127.0.0.1:8080/v1/models`
//! Nothing fictional: a server that does not answer is skipped, model ids come
//! from the server's own listing, and the reply grammar is the same tool fence
//! the bridge parses (`parse_reply` mirrors `arena-bridge/src/tool_parse.ts`).

use super::provider::{BridgeReply, ChatError, Parse};
use crate::http;
use serde_json::{json, Value};
use std::time::Duration;

/// Mirror of `KNOWN_TOOLS` in arena-bridge/src/tool_parse.ts (14 tools).
/// Lockstep: `selftest.ts` pins the TS list; `known_tools_all_have_classes`
/// below pins this list against `crate::tools::class_of`.
pub const KNOWN_TOOLS: [&str; 14] = [
    "Read", "Write", "Edit", "MultiEdit", "Glob", "Grep", "LS", "Bash",
    "TodoWrite", "Task", "WebFetch", "WebSearch", "NotebookRead", "NotebookEdit",
];

/// A reachable local OpenAI-compatible planner.
#[derive(Debug, Clone, PartialEq)]
pub struct LocalPlanner {
    /// Base including version segment, e.g. `http://127.0.0.1:11434/v1`.
    pub base: String,
    pub model: String,
}

/// Complete ```tool fences: (match_start, body_start, body_end, match_end).
/// Mirrors `/```tool[ \t]*\r?\n([\s\S]*?)```/g` (fresh scan, no state).
fn fence_matches(text: &str) -> Vec<(usize, usize, usize, usize)> {
    let mut out = Vec::new();
    let bytes = text.as_bytes();
    let mut from = 0usize;
    while let Some(rel) = text[from..].find("```tool") {
        let tag = from + rel;
        let mut i = tag + 7;
        while i < bytes.len() && (bytes[i] == b' ' || bytes[i] == b'\t') {
            i += 1;
        }
        if i < bytes.len() && bytes[i] == b'\r' {
            i += 1;
        }
        if i >= bytes.len() || bytes[i] != b'\n' {
            from = tag + 7;
            continue; // fence tag requires a newline, like the TS regex
        }
        let body_start = i + 1;
        let Some(close_rel) = text[body_start..].find("```") else {
            from = tag + 7;
            continue; // unclosed fence is not a fence
        };
        let match_end = body_start + close_rel + 3;
        out.push((tag, body_start, body_start + close_rel, match_end));
        from = match_end;
    }
    out
}

/// True when some line starts `DONE:` — mirrors `doneLineIndex` in
/// tool_parse.ts (piece-based, `\r` stripped like JS split(/\r?\n/)).
fn has_done_line(text: &str) -> bool {
    text.split('\n')
        .any(|l| l.strip_suffix('\r').unwrap_or(l).starts_with("DONE:"))
}

/// Parse a model reply with the bridge grammar — an exact mirror of
/// `parseReply` in arena-bridge/src/tool_parse.ts (fence-only replies, DONE
/// lines, concrete invalid reasons).
pub fn parse_reply(text: &str) -> Parse {
    let fences = fence_matches(text);
    if fences.is_empty() {
        if has_done_line(text) {
            return Parse::Done;
        }
        return Parse::Invalid {
            reason: "reply had no ```tool fence and no DONE: line".to_string(),
        };
    }
    if fences.len() > 1 {
        return Parse::Invalid {
            reason: format!("reply contained {} tool fences — exactly one is required", fences.len()),
        };
    }
    // Prose outside the fence is invalid: strip every fence and require the
    // remainder to be empty (after trim).
    let mut outside = String::new();
    let mut cursor = 0usize;
    for (tag, _, _, match_end) in &fences {
        outside.push_str(&text[cursor..*tag]);
        cursor = *match_end;
    }
    outside.push_str(&text[cursor..]);
    if !outside.trim().is_empty() {
        return Parse::Invalid {
            reason: "prose outside the tool fence — the fence must be the entire reply".to_string(),
        };
    }
    let (_, body_start, body_end, _) = fences[0];
    let body = text[body_start..body_end].trim();
    let parsed: Value = match serde_json::from_str(body) {
        Ok(v) => v,
        Err(_) => {
            return Parse::Invalid {
                reason: "tool fence body is not valid JSON".to_string(),
            }
        }
    };
    let obj = match parsed.as_object() {
        Some(o) => o,
        None => {
            return Parse::Invalid {
                reason: "tool fence body must be a JSON object".to_string(),
            }
        }
    };
    let tool = match obj.get("tool").and_then(Value::as_str) {
        Some(t) if !t.is_empty() => t,
        _ => {
            return Parse::Invalid {
                reason: "tool fence is missing a string \"tool\" field".to_string(),
            }
        }
    };
    if !KNOWN_TOOLS.contains(&tool) {
        return Parse::Invalid {
            reason: format!("unknown tool \"{tool}\""),
        };
    }
    match obj.get("input") {
        Some(Value::Object(_)) => Parse::Call {
            tool: tool.to_string(),
            input: obj.get("input").cloned().unwrap_or_else(|| json!({})),
        },
        _ => Parse::Invalid {
            reason: "tool fence is missing an \"input\" object".to_string(),
        },
    }
}

/// Explicit override first (env), else probe the well-known local servers.
/// Each probe is time-boxed; nothing reachable → `None`.
pub async fn detect() -> Option<LocalPlanner> {
    let env_url = std::env::var("FORGE_LOCAL_PLANNER_URL").ok();
    let env_model = std::env::var("FORGE_LOCAL_PLANNER_MODEL").ok();
    if let (Some(url), Some(model)) = (env_url.filter(|s| !s.trim().is_empty()), env_model.filter(|s| !s.trim().is_empty())) {
        let base = url.trim().trim_end_matches('/').to_string();
        return Some(LocalPlanner { base, model: model.trim().to_string() });
    }
    // Ollama: model ids from /api/tags, chat base is its OpenAI-compat /v1.
    if let Ok(v) = probe("http://127.0.0.1:11434", "/api/tags").await {
        let names: Vec<String> = v
            .get("models")
            .and_then(Value::as_array)
            .map(|a| a.iter().filter_map(|m| m.get("name").and_then(Value::as_str).map(String::from)).collect())
            .unwrap_or_default();
        if let Some(model) = names.first() {
            return Some(LocalPlanner {
                base: "http://127.0.0.1:11434/v1".to_string(),
                model: model.clone(),
            });
        }
    }
    // OpenAI-compatible listings (LM Studio, llama.cpp, …).
    for (origin, base) in [
        ("http://127.0.0.1:1234", "http://127.0.0.1:1234/v1"),
        ("http://127.0.0.1:8080", "http://127.0.0.1:8080/v1"),
    ] {
        if let Ok(v) = probe(origin, "/v1/models").await {
            let ids: Vec<String> = v
                .get("data")
                .and_then(Value::as_array)
                .map(|a| a.iter().filter_map(|m| m.get("id").and_then(Value::as_str).map(String::from)).collect())
                .unwrap_or_default();
            if let Some(model) = ids.first() {
                return Some(LocalPlanner { base: base.to_string(), model: model.clone() });
            }
        }
    }
    None
}

async fn probe(origin: &str, path: &str) -> Result<Value, String> {
    let fut = async {
        let (status, body) = http::get(origin, path).await.map_err(|e| format!("{e}"))?;
        if status != 200 {
            return Err(format!("HTTP {status} from {origin}{path}"));
        }
        serde_json::from_str::<Value>(&body).map_err(|e| format!("bad JSON from {origin}{path}: {e}"))
    };
    tokio::time::timeout(Duration::from_millis(800), fut)
        .await
        .map_err(|_| format!("timeout probing {origin}{path}"))?
}

/// Split `http://host:port/v1` into (`http://host:port`, `/v1`) for the
/// base+path style of `crate::http`.
fn split_origin(base: &str) -> (&str, &str) {
    let scheme_end = base.find("://").map(|i| i + 3).unwrap_or(0);
    let rest = &base[scheme_end..];
    match rest.find('/') {
        Some(i) => {
            let prefix_len = base.len() - rest.len() + i;
            (&base[..prefix_len], &rest[i..])
        }
        None => (base, ""),
    }
}

impl LocalPlanner {
    /// Non-streaming OpenAI-compatible chat completion. `messages` are the same
    /// wire messages the bridge would receive (repair prompts included).
    pub async fn chat(&self, messages: &[Value]) -> Result<BridgeReply, ChatError> {
        let body = json!({
            "model": self.model,
            "messages": messages,
            "stream": false,
        });
        let (origin, prefix) = split_origin(self.base.trim_end_matches('/'));
        let path = format!("{prefix}/chat/completions");
        let body_str = body.to_string();
        let fut = async {
            let (status, text) = http::request(origin, "POST", &path, Some(&body_str))
                .await
                .map_err(|e| format!("{e}"))?;
            Ok::<(u16, String), String>((status, text))
        };
        let (status, text) = match tokio::time::timeout(Duration::from_secs(120), fut).await {
            Ok(Ok(ok)) => ok,
            Ok(Err(e)) => {
                return Err(ChatError::Down {
                    code: "bridge-down".to_string(),
                    message: format!("local planner request failed: {e}"),
                })
            }
            Err(_) => {
                return Err(ChatError::Down {
                    code: "bridge-down".to_string(),
                    message: "local planner timed out after 120s".to_string(),
                })
            }
        };
        if status != 200 {
            return Err(ChatError::Down {
                code: "bridge-down".to_string(),
                message: format!("local planner HTTP {status}: {}", text.chars().take(160).collect::<String>()),
            });
        }
        let v: Value = serde_json::from_str(&text).map_err(|e| ChatError::Down {
            code: "bridge-down".to_string(),
            message: format!("local planner returned non-JSON: {e}"),
        })?;
        let content = v
            .pointer("/choices/0/message/content")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        if content.is_empty() {
            return Err(ChatError::Down {
                code: "bridge-down".to_string(),
                message: "local planner returned an empty message".to_string(),
            });
        }
        let prompt_est = v.pointer("/usage/prompt_tokens").and_then(Value::as_u64);
        let completion_est = v.pointer("/usage/completion_tokens").and_then(Value::as_u64);
        let parse = parse_reply(&content);
        Ok(BridgeReply {
            input_est: prompt_est.unwrap_or((content.len() / 4) as u64),
            output_est: completion_est.unwrap_or((content.len() / 4) as u64),
            text: content,
            parse,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tools::class_of;

    // Vectors ported 1:1 from arena-bridge/scripts/selftest.ts.
    #[test]
    fn call_ok() {
        match parse_reply("```tool\n{\"tool\":\"Read\",\"input\":{\"file_path\":\"a.txt\"}}\n```") {
            Parse::Call { tool, input } => {
                assert_eq!(tool, "Read");
                assert_eq!(input["file_path"], "a.txt");
            }
            other => panic!("expected call, got {other:?}"),
        }
    }

    #[test]
    fn done_one_liner() {
        assert!(matches!(parse_reply("DONE: the answer is 42"), Parse::Done));
    }

    #[test]
    fn done_block() {
        assert!(matches!(parse_reply("Reasoning first.\nDONE:\nfinal text"), Parse::Done));
    }

    #[test]
    fn prose_around_fence_is_invalid() {
        assert!(matches!(
            parse_reply("Sure!\n```tool\n{\"tool\":\"LS\",\"input\":{}}\n```"),
            Parse::Invalid { reason } if reason.contains("prose outside")
        ));
    }

    #[test]
    fn two_fences_are_invalid() {
        assert!(matches!(
            parse_reply("```tool\n{\"tool\":\"LS\",\"input\":{}}\n```\n```tool\n{\"tool\":\"LS\",\"input\":{}}\n```"),
            Parse::Invalid { reason } if reason.contains("exactly one")
        ));
    }

    #[test]
    fn bare_prose_is_invalid() {
        assert!(matches!(
            parse_reply("just chatting"),
            Parse::Invalid { reason } if reason.contains("no ```tool fence")
        ));
    }

    #[test]
    fn bad_json_is_invalid() {
        assert!(matches!(
            parse_reply("```tool\n{not json}\n```"),
            Parse::Invalid { reason } if reason.contains("JSON")
        ));
    }

    #[test]
    fn unknown_tool_is_invalid() {
        assert!(matches!(
            parse_reply("```tool\n{\"tool\":\"LaunchRockets\",\"input\":{}}\n```"),
            Parse::Invalid { reason } if reason.contains("LaunchRockets")
        ));
    }

    #[test]
    fn known_tools_all_have_classes() {
        // Lockstep with the bridge: every fence-legal tool must be a real tool.
        assert_eq!(KNOWN_TOOLS.len(), 14);
        for t in KNOWN_TOOLS {
            assert_ne!(class_of(t), "unknown", "KNOWN_TOOLS entry {t} is not a real tool");
        }
    }

    #[test]
    fn split_origin_paths() {
        assert_eq!(
            split_origin("http://127.0.0.1:11434/v1"),
            ("http://127.0.0.1:11434", "/v1")
        );
        assert_eq!(split_origin("http://127.0.0.1:8080"), ("http://127.0.0.1:8080", ""));
        assert_eq!(
            split_origin("http://127.0.0.1:1234/v1"),
            ("http://127.0.0.1:1234", "/v1")
        );
    }
}
