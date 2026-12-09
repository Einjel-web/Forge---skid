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
/// Lockstep: `selftest.ts` pins the TS list; `local_parse` tests below pin
/// this list against `crate::tools::class_of`.
pub const KNOWN_TOOLS: [&str; 14] = [
    "Bash", "Edit", "Glob", "Grep", "LS", "MultiEdit", "NotebookEdit",
    "NotebookRead", "Read", "Task", "TodoWrite", "WebFetch", "WebSearch", "Write",
];

/// A reachable local OpenAI-compatible planner.
#[derive(Debug, Clone, PartialEq)]
pub struct LocalPlanner {
    /// Base including version segment, e.g. `http://127.0.0.1:11434/v1`.
    pub base: String,
    pub model: String,
}

/// Parse a model reply with the bridge grammar (exact mirror of `parseReply`).
pub fn parse_reply(text: &str) -> Parse {
    let stripped = text.trim();
    let lang = stripped.find("```tool");
    let done = stripped.find("DONE:");
    let (start, after_fence) = match (lang, done) {
        (Some(l), Some(d)) if l < d => (Some(l), l + 7),
        (Some(l), None) => (Some(l), l + 7),
        _ => (None, 0),
    };
    match start {
        Some(i) => {
            let mut cut = i;
            let mut j = i;
            for rest in stripped[i..].split_inclusive('\n').skip(1) {
                if rest.trim_end() == "```" {
                    break;
                }
                j += rest.len();
                cut = j;
            }
            let cut = cut.clamp(i + 7, stripped.len().max(i + 7));
            let inner = &stripped[i..cut];
            match inner.find('{') {
                Some(o) => match serde_json::from_str::<Value>(inner[o..].trim()) {
                    Ok(v) if v.is_object() => match v.get("tool").and_then(Value::as_str) {
                        Some(t) if KNOWN_TOOLS.contains(&t) => Parse::Call {
                            tool: t.to_string(),
                            input: v.get("input").cloned().unwrap_or_else(|| json!({})),
                        },
                        Some(t) => Parse::Invalid {
                            reason: format!("unknown tool {t:?} (not one of 14)"),
                        },
                        None => Parse::Invalid {
                            reason: "missing required \"tool\" field".to_string(),
                        },
                    },
                    Ok(_) => Parse::Invalid {
                        reason: "tool block payload is not a JSON object".to_string(),
                    },
                    Err(e) => Parse::Invalid {
                        reason: format!("malformed JSON in tool block: {e}"),
                    },
                },
                None => Parse::Invalid {
                    reason: "no JSON object in tool block".to_string(),
                },
            }
        }
        None => Parse::Invalid {
            reason: "reply had no ```tool fence and no DONE: line".to_string(),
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

    #[test]
    fn parse_done() {
        assert!(matches!(parse_reply("all good. DONE: ok"), Parse::Done));
    }

    #[test]
    fn parse_call() {
        match parse_reply("```tool\n{\"tool\":\"Read\",\"input\":{\"file_path\":\"/tmp/x\"}}\n```") {
            Parse::Call { tool, input } => {
                assert_eq!(tool, "Read");
                assert_eq!(input["file_path"], "/tmp/x");
            }
            other => panic!("expected call, got {other:?}"),
        }
    }

    #[test]
    fn parse_unknown_tool() {
        assert!(matches!(
            parse_reply("```tool\n{\"tool\":\"Frobnicate\"}\n```"),
            Parse::Invalid { .. }
        ));
    }

    #[test]
    fn parse_malformed_json() {
        assert!(matches!(
            parse_reply("```tool\n{\"tool\": oops\n```"),
            Parse::Invalid { .. }
        ));
    }

    #[test]
    fn parse_no_fence_is_invalid() {
        assert!(matches!(
            parse_reply("just prose, no structure"),
            Parse::Invalid { reason } if reason.contains("no ```tool fence")
        ));
    }

    #[test]
    fn parse_missing_tool_field() {
        assert!(matches!(
            parse_reply("```tool\n{\"input\":{}}\n```"),
            Parse::Invalid { reason } if reason.contains("tool")
        ));
    }

    #[test]
    fn parse_multiline_input_preserved() {
        match parse_reply("```tool\n{\"tool\":\"Write\",\"input\":{\"file_path\":\"/tmp/a\",\"content\":\"line1\\nline2\"}}\n```") {
            Parse::Call { input, .. } => assert_eq!(input["content"], "line1\nline2"),
            other => panic!("expected call, got {other:?}"),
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

    #[test]
    fn known_tools_all_have_classes() {
        // Lockstep with the bridge: every fence-legal tool must be a real tool.
        assert_eq!(KNOWN_TOOLS.len(), 14);
        for t in KNOWN_TOOLS {
            assert_ne!(class_of(t), "unknown", "KNOWN_TOOLS entry {t} is not a real tool");
        }
    }
}
