//! Bridge client (§2/§6.1): the ONLY provider is `arena` via the local
//! bridge — no chain, no fallback (§0.6). All network I/O is loopback HTTP.
//! Streaming: SSE deltas are forwarded to the UI as they arrive; the final
//! `done` event carries the authoritative text + parse + usage (§4.2: the
//! assembled text is not authoritative until the bridge says so).

use serde_json::{json, Value};

use crate::http;

#[derive(Debug, Clone)]
pub enum Parse {
    Done,
    Invalid { reason: String },
    Call { tool: String, input: Value },
    Missing,
}

#[derive(Debug, Clone)]
pub struct BridgeReply {
    pub text: String,
    pub parse: Parse,
    pub input_est: u64,
    pub output_est: u64,
}

#[derive(Debug)]
pub enum ChatError {
    /// Bridge unreachable / selector failure / logged out → pause (§6.6).
    Down { code: String, message: String },
    /// Rate limited (§6.6 retry matrix: sleep, retry same turn ≤5 → pause).
    RateLimited { retry_after_secs: u64 },
}

pub struct Bridge {
    pub base: String, // http://127.0.0.1:20140
    pub port: u16,
}

impl Bridge {
    pub fn new(port: u16) -> Self {
        Self {
            base: format!("http://127.0.0.1:{port}"),
            port,
        }
    }

    /// One planner call. `on_delta` receives streamed fragments as the bridge
    /// emits them (forwarded to the session's event bus).
    pub async fn chat(
        &self,
        conversation: &str,
        messages: &[Value],
        workspace: &str,
        purpose: &str,
        repair_count: u32,
        mut on_delta: impl FnMut(&str),
    ) -> Result<BridgeReply, ChatError> {
        let body = json!({
            "mode": "chat",
            "conversation_id": conversation,
            "messages": messages,
            "workspace": workspace,
            "purpose": purpose,
            "repair_count": repair_count,
        })
        .to_string();

        let mut final_reply: Option<BridgeReply> = None;
        let mut stream_error: Option<(String, String)> = None;

        let (status, err_body) = http::sse(
            &self.base,
            "/v1/chat/completions",
            &body,
            |event, data| match event {
                "delta" => on_delta(data),
                "done" => {
                    if let Ok(v) = serde_json::from_str::<Value>(data) {
                        let parse = match v.get("parse").and_then(|p| p.get("kind")).and_then(|k| k.as_str()) {
                            Some("done") => Parse::Done,
                            Some("invalid") => Parse::Invalid {
                                reason: v["parse"]["reason"].as_str().unwrap_or("invalid format").to_string(),
                            },
                            Some("call") => Parse::Call {
                                tool: v["parse"]["tool"].as_str().unwrap_or("").to_string(),
                                input: v["parse"].get("input").cloned().unwrap_or_else(|| json!({})),
                            },
                            _ => Parse::Missing,
                        };
                        final_reply = Some(BridgeReply {
                            text: v["text"].as_str().unwrap_or("").to_string(),
                            parse,
                            input_est: v["usage"]["input_est"].as_u64().unwrap_or(0),
                            output_est: v["usage"]["output_est"].as_u64().unwrap_or(0),
                        });
                    }
                }
                "error" => {
                    if let Ok(v) = serde_json::from_str::<Value>(data) {
                        stream_error = Some((
                            v["code"].as_str().unwrap_or("bridge-error").to_string(),
                            v["message"].as_str().unwrap_or("").to_string(),
                        ));
                    } else {
                        stream_error = Some(("bridge-error".into(), data.to_string()));
                    }
                }
                _ => {}
            },
        )
        .await
        .map_err(|e| ChatError::Down {
            code: "bridge-down".into(),
            message: e.0,
        })?;

        if status == 429 {
            let retry = serde_json::from_str::<Value>(&err_body)
                .ok()
                .and_then(|v| v["retry_after"].as_u64())
                .unwrap_or(3);
            return Err(ChatError::RateLimited {
                retry_after_secs: retry,
            });
        }
        if status != 200 {
            let (code, message) = serde_json::from_str::<Value>(&err_body)
                .map(|v| {
                    (
                        v["code"].as_str().unwrap_or(&format!("bridge-http-{status}")).to_string(),
                        v["message"].as_str().unwrap_or("").to_string(),
                    )
                })
                .unwrap_or((format!("bridge-http-{status}"), err_body.chars().take(500).collect()));
            return Err(ChatError::Down { code, message });
        }
        if let Some((code, message)) = stream_error {
            return Err(ChatError::Down { code, message });
        }
        final_reply.ok_or_else(|| ChatError::Down {
            code: "bridge-stream-ended".into(),
            message: "stream closed without a done event".into(),
        })
    }
}

/// Bridge /health (guardian + doctor).
pub async fn health(port: u16) -> Result<Value, String> {
    let (status, text) = http::get(&format!("http://127.0.0.1:{port}"), "/health")
        .await
        .map_err(|e| e.0)?;
    if status != 200 {
        return Err(format!("bridge health HTTP {status}"));
    }
    serde_json::from_str::<Value>(&text).map_err(|e| {
        let preview: String = text.chars().take(160).collect();
        format!("health HTTP {status} but body is not JSON ({e}); body starts: {preview:?}")
    })
}
