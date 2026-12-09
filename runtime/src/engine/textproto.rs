//! Text tool protocol — the fallback for models/servers without native tool
//! calling (many small local models). The model replies with exactly one
//! fenced block tagged `tool` whose body is `{"tool": "...", "input": {...}}`,
//! or with its final answer. Native tool calling (see `llm.rs`) is preferred;
//! this grammar is only used when a provider has `text_tools` set or rejects
//! the `tools` parameter.

use serde_json::{json, Value};

#[derive(Debug, Clone)]
pub enum Parse {
    Done,
    Invalid { reason: String },
    Call { tool: String, input: Value },
}

/// The 14 FORGE tool names the grammar accepts (lockstep with
/// `crate::tools::class_of`, pinned by a test below).
pub const KNOWN_TOOLS: [&str; 14] = [
    "Read", "Write", "Edit", "MultiEdit", "Glob", "Grep", "LS", "Bash",
    "TodoWrite", "Task", "WebFetch", "WebSearch", "NotebookRead", "NotebookEdit",
];

/// Instructions appended to the system prompt in text-tool mode.
pub const TEXT_PROTOCOL: &str = "Tool protocol (this model has no native tool calling):
- To call a tool, reply with ONE fenced code block tagged tool and nothing else. Its body is JSON: {\"tool\": \"<name>\", \"input\": {...}}.
- One call per reply. Wait for the RESULT message before the next call.
- When the task is finished, reply with your final answer as plain text (optionally starting with DONE:), with no tool block.";

/// True when the text contains anything that looks like an attempted tool
/// fence — used to tell a malformed call (repair) from a final answer.
pub fn has_fence_attempt(text: &str) -> bool {
    text.contains("```tool")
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

/// Strict parse: the reply must be exactly one tool fence, or contain a
/// `DONE:` line. Invalid replies carry a concrete reason.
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

/// Lenient reading used by the engine: a reply with exactly ONE tool fence is
/// a call even when the model wrapped it in prose (small local models do
/// this constantly); no fence at all is the final answer. Only a malformed or
/// duplicated fence is invalid (→ repair prompt).
pub fn parse_lenient(text: &str) -> Parse {
    let fences = fence_matches(text);
    match fences.len() {
        0 => Parse::Done,
        1 => {
            let (tag, body_start, body_end, match_end) = fences[0];
            // Re-run the strict parser on the fence alone so every JSON /
            // tool-name check stays in one place.
            let _ = (body_start, body_end);
            parse_reply(&text[tag..match_end])
        }
        n => Parse::Invalid {
            reason: format!("reply contained {n} tool fences — exactly one is allowed per reply"),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tools::class_of;

    // Grammar vectors for the text tool protocol.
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
        // Every fence-legal tool must be a real tool.
        assert_eq!(KNOWN_TOOLS.len(), 14);
        for t in KNOWN_TOOLS {
            assert_ne!(class_of(t), "unknown", "KNOWN_TOOLS entry {t} is not a real tool");
        }
    }

    #[test]
    fn lenient_accepts_prose_around_one_fence() {
        match parse_lenient("Let me look.
```tool
{\"tool\":\"LS\",\"input\":{}}
```
thanks") {
            Parse::Call { tool, .. } => assert_eq!(tool, "LS"),
            other => panic!("expected call, got {other:?}"),
        }
    }

    #[test]
    fn lenient_plain_text_is_final_answer() {
        assert!(matches!(parse_lenient("All tests pass now."), Parse::Done));
    }

    #[test]
    fn lenient_still_rejects_bad_json() {
        assert!(matches!(parse_lenient("```tool
{oops}
```"), Parse::Invalid { .. }));
    }
}
