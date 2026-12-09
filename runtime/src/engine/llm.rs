//! Model providers. FORGE talks to models only through their official,
//! OpenAI-compatible chat-completions APIs — no browser automation, no
//! scraping. Presets:
//!
//! | id           | endpoint                                                   | key            |
//! |--------------|------------------------------------------------------------|----------------|
//! | `gemini`     | https://generativelanguage.googleapis.com/v1beta/openai    | GEMINI_API_KEY |
//! | `openrouter` | https://openrouter.ai/api/v1                               | OPENROUTER_API_KEY |
//! | `ollama`     | http://127.0.0.1:11434/v1  (local, offline, no key)        | —              |
//! | `custom`     | any OpenAI-compatible base URL                             | optional       |
//!
//! Providers form an ordered chain. A turn goes to the first usable provider;
//! on a rate limit or outage the next one is tried, and every switch is
//! reported to the session (never silent). Keys live in
//! `<data_dir>/providers.json` (or environment variables) and are only ever
//! sent to their own provider.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::engine::session::{Msg, ToolCallRec};
use crate::engine::textproto::{self, Parse};

// ---------------------------------------------------------------------------
// Configuration
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct ProviderCfg {
    /// gemini | openrouter | ollama | custom
    pub id: String,
    #[serde(default = "yes")]
    pub enabled: bool,
    pub base_url: String,
    #[serde(default)]
    pub api_key: String,
    /// Empty = pick automatically from the provider's model list.
    #[serde(default)]
    pub model: String,
    /// Use the fenced text protocol instead of native tool calling (for
    /// models that do not support `tools`). Set automatically when a server
    /// rejects the `tools` parameter.
    #[serde(default)]
    pub text_tools: bool,
}

fn yes() -> bool {
    true
}

pub const GEMINI_BASE: &str = "https://generativelanguage.googleapis.com/v1beta/openai";
pub const OPENROUTER_BASE: &str = "https://openrouter.ai/api/v1";
pub const OLLAMA_BASE: &str = "http://127.0.0.1:11434/v1";

impl ProviderCfg {
    pub fn needs_key(&self) -> bool {
        matches!(self.id.as_str(), "gemini" | "openrouter")
    }

    pub fn usable(&self) -> bool {
        self.enabled && !self.base_url.trim().is_empty() && (!self.needs_key() || !self.api_key.trim().is_empty())
    }

    fn env_key(&self) -> Option<String> {
        let names: &[&str] = match self.id.as_str() {
            "gemini" => &["GEMINI_API_KEY", "GOOGLE_API_KEY"],
            "openrouter" => &["OPENROUTER_API_KEY"],
            "custom" => &["FORGE_LLM_API_KEY"],
            _ => &[],
        };
        names
            .iter()
            .filter_map(|n| std::env::var(n).ok())
            .find(|v| !v.trim().is_empty())
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Settings {
    pub providers: Vec<ProviderCfg>,
}

impl Default for Settings {
    fn default() -> Self {
        let custom_base = std::env::var("FORGE_LLM_BASE_URL").unwrap_or_default();
        Settings {
            providers: vec![
                ProviderCfg {
                    id: "gemini".into(),
                    enabled: true,
                    base_url: GEMINI_BASE.into(),
                    api_key: String::new(),
                    model: String::new(),
                    text_tools: false,
                },
                ProviderCfg {
                    id: "openrouter".into(),
                    enabled: true,
                    base_url: OPENROUTER_BASE.into(),
                    api_key: String::new(),
                    model: String::new(),
                    text_tools: false,
                },
                ProviderCfg {
                    id: "ollama".into(),
                    enabled: true,
                    base_url: OLLAMA_BASE.into(),
                    api_key: String::new(),
                    model: String::new(),
                    text_tools: false,
                },
                ProviderCfg {
                    id: "custom".into(),
                    enabled: !custom_base.trim().is_empty(),
                    base_url: custom_base,
                    api_key: String::new(),
                    model: std::env::var("FORGE_LLM_MODEL").unwrap_or_default(),
                    text_tools: false,
                },
            ],
        }
    }
}

/// What the UI may see: never the key itself.
pub fn public_view(p: &ProviderCfg) -> Value {
    let key = p.api_key.trim();
    let hint = if key.len() >= 8 {
        format!("…{}", &key[key.len() - 4..])
    } else if key.is_empty() {
        String::new()
    } else {
        "set".into()
    };
    json!({
        "id": p.id,
        "enabled": p.enabled,
        "base_url": p.base_url,
        "model": p.model,
        "text_tools": p.text_tools,
        "needs_key": p.needs_key(),
        "key_set": !key.is_empty(),
        "key_hint": hint,
        "usable": p.usable(),
    })
}

// ---------------------------------------------------------------------------
// Replies and errors
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
pub struct Call {
    pub id: String,
    pub name: String,
    pub input: Value,
}

#[derive(Debug, Clone)]
pub struct Reply {
    /// Assistant text (final answer, or commentary next to tool calls).
    pub text: String,
    /// Tool calls to execute, in order. Empty = the model is finished.
    pub calls: Vec<Call>,
    /// Set when the reply tried to call a tool but was malformed.
    pub invalid: Option<String>,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub provider: String,
    pub model: String,
    /// Providers that failed before this one served the turn (shown to the
    /// user: a fallback is never silent, and it means the code went to a
    /// different provider).
    pub fallback_from: Vec<String>,
}

#[derive(Debug)]
pub enum ChatError {
    /// Every usable provider is rate-limited; retry after this many seconds.
    RateLimited { retry_after_secs: u64, detail: String },
    /// No provider could serve the turn (unconfigured, unreachable, auth...).
    Down { code: String, message: String },
}

impl std::fmt::Display for ChatError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ChatError::RateLimited { retry_after_secs, detail } => {
                write!(f, "rate-limited (retry in {retry_after_secs}s): {detail}")
            }
            ChatError::Down { code, message } => write!(f, "{code}: {message}"),
        }
    }
}

/// One provider's failure, before the chain decides what to do with it.
#[derive(Debug)]
enum TryErr {
    RateLimited(u64, String),
    ToolsUnsupported(String),
    Fatal(String, String), // (code, message)
}

// ---------------------------------------------------------------------------
// The provider chain
// ---------------------------------------------------------------------------

pub struct Llm {
    client: reqwest::Client,
    path: PathBuf,
    settings: std::sync::RwLock<Settings>,
    /// provider id → auto-picked model (cleared when settings change).
    model_cache: Mutex<HashMap<String, String>>,
    /// provider ids that rejected native tools this run.
    text_mode: Mutex<HashSet<String>>,
}

impl Llm {
    pub fn new(data_dir: &std::path::Path) -> Self {
        let path = data_dir.join("providers.json");
        let settings = load_settings(&path);
        let client = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(15))
            .timeout(Duration::from_secs(300))
            .user_agent(concat!("forge-runtime/", env!("CARGO_PKG_VERSION")))
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());
        Self {
            client,
            path,
            settings: std::sync::RwLock::new(settings),
            model_cache: Mutex::new(HashMap::new()),
            text_mode: Mutex::new(HashSet::new()),
        }
    }

    /// Effective settings: file values, with keys filled from the environment
    /// when the file has none.
    pub fn settings(&self) -> Settings {
        let mut s = self.settings.read().unwrap_or_else(|e| e.into_inner()).clone();
        for p in &mut s.providers {
            if p.api_key.trim().is_empty() {
                if let Some(k) = p.env_key() {
                    p.api_key = k;
                }
            }
        }
        s
    }

    pub fn public_settings(&self) -> Value {
        let s = self.settings();
        json!({
            "providers": s.providers.iter().map(public_view).collect::<Vec<_>>(),
            "file": self.path.display().to_string(),
        })
    }

    /// Apply an update from the UI. `api_key` absent/null keeps the stored
    /// key, "" clears it. Order of the list is the fallback order.
    pub fn update(&self, body: &Value) -> Result<(), String> {
        let list = body
            .get("providers")
            .and_then(Value::as_array)
            .ok_or("body must be {\"providers\": [...]}")?;
        let current = self.settings.read().unwrap_or_else(|e| e.into_inner()).clone();
        let mut next = Vec::new();
        for item in list {
            let id = item.get("id").and_then(Value::as_str).ok_or("provider without id")?;
            if !matches!(id, "gemini" | "openrouter" | "ollama" | "custom") {
                return Err(format!("unknown provider id '{id}'"));
            }
            let mut p = current
                .providers
                .iter()
                .find(|c| c.id == id)
                .cloned()
                .unwrap_or_else(|| Settings::default().providers.into_iter().find(|c| c.id == id).unwrap());
            if let Some(v) = item.get("enabled").and_then(Value::as_bool) {
                p.enabled = v;
            }
            if let Some(v) = item.get("model").and_then(Value::as_str) {
                p.model = v.trim().to_string();
            }
            if let Some(v) = item.get("text_tools").and_then(Value::as_bool) {
                p.text_tools = v;
            }
            if let Some(v) = item.get("base_url").and_then(Value::as_str) {
                let v = v.trim().trim_end_matches('/').to_string();
                if !v.is_empty() && !(v.starts_with("https://") || v.starts_with("http://")) {
                    return Err(format!("{id}: base_url must start with http:// or https://"));
                }
                // Plain http only for this machine: a key must never cross the
                // network unencrypted.
                if v.starts_with("http://") && !is_loopback_url(&v) {
                    return Err(format!("{id}: plain http:// is only allowed for 127.0.0.1/localhost — use https://"));
                }
                p.base_url = v;
            }
            if let Some(v) = item.get("api_key").and_then(Value::as_str) {
                p.api_key = v.trim().to_string();
            }
            if next.iter().any(|n: &ProviderCfg| n.id == p.id) {
                return Err(format!("provider '{id}' listed twice"));
            }
            next.push(p);
        }
        let new_settings = Settings { providers: next };
        save_settings(&self.path, &new_settings)?;
        *self.settings.write().unwrap_or_else(|e| e.into_inner()) = new_settings;
        self.model_cache.lock().unwrap_or_else(|e| e.into_inner()).clear();
        self.text_mode.lock().unwrap_or_else(|e| e.into_inner()).clear();
        Ok(())
    }

    /// Resolve the model a provider will use (configured, or auto-picked from
    /// its listing). Also the cheapest "is this key working?" probe: listing
    /// models costs no tokens.
    pub async fn resolve_model(&self, p: &ProviderCfg) -> Result<String, String> {
        if !p.model.trim().is_empty() {
            return Ok(p.model.trim().to_string());
        }
        if let Some(m) = self.model_cache.lock().unwrap_or_else(|e| e.into_inner()).get(&p.id) {
            return Ok(m.clone());
        }
        let ids = self.list_models(p).await?;
        let picked = pick_model(&p.id, &ids).ok_or_else(|| {
            if p.id == "ollama" {
                "Ollama is running but has no models — run `ollama pull qwen2.5-coder` (or any model)".to_string()
            } else {
                format!("{}: no suitable model in the provider's list — set one in Settings", p.id)
            }
        })?;
        self.model_cache
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(p.id.clone(), picked.clone());
        Ok(picked)
    }

    /// Model ids from `GET {base}/models` (OpenRouter entries without tool
    /// support are dropped when the listing says so).
    pub async fn list_models(&self, p: &ProviderCfg) -> Result<Vec<String>, String> {
        let url = format!("{}/models", p.base_url.trim_end_matches('/'));
        let mut req = self.client.get(&url).timeout(Duration::from_secs(15));
        if !p.api_key.trim().is_empty() {
            req = req.bearer_auth(p.api_key.trim());
        }
        let resp = req.send().await.map_err(|e| format!("{}: cannot reach {url}: {}", p.id, short_err(&e)))?;
        let status = resp.status().as_u16();
        let text = resp.text().await.unwrap_or_default();
        if status == 401 || status == 403 {
            return Err(format!("{}: API key rejected (HTTP {status})", p.id));
        }
        if status != 200 {
            return Err(format!("{}: model list HTTP {status}: {}", p.id, preview(&text)));
        }
        let v: Value = serde_json::from_str(&text).map_err(|e| format!("{}: model list is not JSON: {e}", p.id))?;
        let data = v.get("data").and_then(Value::as_array).cloned().unwrap_or_default();
        Ok(data
            .iter()
            .filter(|m| {
                // OpenRouter lists supported_parameters; keep tool-capable ones.
                match m.get("supported_parameters").and_then(Value::as_array) {
                    Some(params) => params.iter().any(|x| x.as_str() == Some("tools")),
                    None => true,
                }
            })
            .filter_map(|m| m.get("id").and_then(Value::as_str))
            .map(|id| id.trim_start_matches("models/").to_string())
            .collect())
    }

    /// One model turn through the chain. `with_tools: false` is used for
    /// compaction (plain text answer wanted).
    pub async fn chat(&self, system: &str, msgs: &[Msg], with_tools: bool) -> Result<Reply, ChatError> {
        let settings = self.settings();
        let usable: Vec<ProviderCfg> = settings.providers.into_iter().filter(|p| p.usable()).collect();
        if usable.is_empty() {
            return Err(ChatError::Down {
                code: "no-provider".into(),
                message: "no model provider is configured. Open Settings → Model providers and add a free Gemini API key \
                          (https://aistudio.google.com/apikey), an OpenRouter key, or start Ollama for offline use."
                    .into(),
            });
        }
        let mut failures: Vec<String> = Vec::new();
        // Failures worth telling the user about when a later provider answers.
        // A local server that simply is not running (e.g. Ollama not started)
        // is skipped quietly: nothing was sent anywhere, so there is no
        // privacy-relevant switch to report on every turn.
        let mut notable: Vec<String> = Vec::new();
        let mut min_retry: Option<u64> = None;
        for p in &usable {
            let model = match self.resolve_model(p).await {
                Ok(m) => m,
                Err(e) => {
                    if !(is_loopback_url(&p.base_url) && e.contains("cannot reach")) {
                        notable.push(e.clone());
                    }
                    failures.push(e);
                    continue;
                }
            };
            let text_mode = p.text_tools || self.text_mode.lock().unwrap_or_else(|e| e.into_inner()).contains(&p.id);
            let mut attempt = self.try_provider(p, &model, system, msgs, with_tools, text_mode).await;
            if matches!(attempt, Err(TryErr::ToolsUnsupported(_))) {
                // The server refused `tools`: remember, and retry this same
                // provider with the text protocol.
                self.text_mode.lock().unwrap_or_else(|e| e.into_inner()).insert(p.id.clone());
                attempt = self.try_provider(p, &model, system, msgs, with_tools, true).await;
            }
            match attempt {
                Ok(mut r) => {
                    r.provider = p.id.clone();
                    r.model = model;
                    r.fallback_from = notable;
                    return Ok(r);
                }
                Err(e) => {
                    let line = match e {
                        TryErr::RateLimited(secs, why) => {
                            min_retry = Some(min_retry.map_or(secs, |m| m.min(secs)));
                            format!("{} rate-limited: {why}", p.id)
                        }
                        TryErr::ToolsUnsupported(why) => format!("{}: {why}", p.id),
                        TryErr::Fatal(code, why) => format!("{} {code}: {why}", p.id),
                    };
                    notable.push(line.clone());
                    failures.push(line);
                }
            }
        }
        if let Some(secs) = min_retry {
            return Err(ChatError::RateLimited {
                retry_after_secs: secs,
                detail: failures.join(" | "),
            });
        }
        if notable.is_empty() {
            // Only local servers were configured and none is running.
            return Err(ChatError::Down {
                code: "no-provider".into(),
                message: "no model is reachable: Ollama (or your local server) is not running. Start it, or open \
                          Settings → Model providers and add a free Gemini API key (https://aistudio.google.com/apikey)."
                    .into(),
            });
        }
        Err(ChatError::Down {
            code: "provider-error".into(),
            message: failures.join(" | "),
        })
    }

    async fn try_provider(
        &self,
        p: &ProviderCfg,
        model: &str,
        system: &str,
        msgs: &[Msg],
        with_tools: bool,
        text_mode: bool,
    ) -> Result<Reply, TryErr> {
        let native = with_tools && !text_mode;
        let system_full = if with_tools && text_mode {
            format!("{system}\n\n{}", textproto::TEXT_PROTOCOL)
        } else {
            system.to_string()
        };
        let mut messages = vec![json!({"role": "system", "content": system_full})];
        messages.extend(wire_messages(msgs, native));
        let mut body = json!({
            "model": model,
            "messages": messages,
            "stream": false,
        });
        if native {
            body["tools"] = Value::Array(crate::tools::tool_specs());
            body["tool_choice"] = json!("auto");
        }
        let url = format!("{}/chat/completions", p.base_url.trim_end_matches('/'));
        let mut req = self.client.post(&url).json(&body);
        if !p.api_key.trim().is_empty() {
            req = req.bearer_auth(p.api_key.trim());
        }
        if p.id == "openrouter" {
            req = req.header("X-Title", "FORGE");
        }
        let resp = match req.send().await {
            Ok(r) => r,
            Err(e) => {
                let code = if e.is_timeout() { "timeout" } else { "unreachable" };
                return Err(TryErr::Fatal(code.into(), short_err(&e)));
            }
        };
        let status = resp.status().as_u16();
        let retry_after = resp
            .headers()
            .get(reqwest::header::RETRY_AFTER)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.trim().parse::<u64>().ok());
        let text = resp.text().await.unwrap_or_default();
        match status {
            200 => {}
            429 => return Err(TryErr::RateLimited(retry_after.unwrap_or(20).clamp(1, 300), preview(&text))),
            401 | 403 => return Err(TryErr::Fatal("auth".into(), format!("API key rejected (HTTP {status})"))),
            400 | 404 | 422 | 500 if native && mentions_tools(&text) => {
                return Err(TryErr::ToolsUnsupported(preview(&text)))
            }
            503 | 502 | 504 => return Err(TryErr::Fatal(format!("http-{status}"), "provider overloaded or down".into())),
            _ => return Err(TryErr::Fatal(format!("http-{status}"), preview(&text))),
        }
        let v: Value = serde_json::from_str(&text)
            .map_err(|e| TryErr::Fatal("bad-json".into(), format!("{e}: {}", preview(&text))))?;
        if let Some(err) = v.get("error") {
            // Some gateways return 200 with an error object.
            let msg = err.get("message").and_then(Value::as_str).unwrap_or("error").to_string();
            let code = err.get("code").and_then(Value::as_u64).unwrap_or(0);
            if code == 429 {
                return Err(TryErr::RateLimited(retry_after.unwrap_or(20), msg));
            }
            return Err(TryErr::Fatal("provider-error".into(), msg));
        }
        let input_tokens = v.pointer("/usage/prompt_tokens").and_then(Value::as_u64).unwrap_or(0);
        let output_tokens = v.pointer("/usage/completion_tokens").and_then(Value::as_u64).unwrap_or(0);
        let message = v.pointer("/choices/0/message").cloned().unwrap_or(Value::Null);
        let mut reply = parse_message(&message, with_tools);
        if reply.text.is_empty() && reply.calls.is_empty() && reply.invalid.is_none() {
            let finish = v.pointer("/choices/0/finish_reason").and_then(Value::as_str).unwrap_or("?");
            return Err(TryErr::Fatal("empty-reply".into(), format!("model returned an empty message (finish_reason={finish})")));
        }
        reply.input_tokens = input_tokens;
        reply.output_tokens = if output_tokens > 0 { output_tokens } else { (reply.text.len() / 4) as u64 };
        Ok(reply)
    }
}

fn mentions_tools(body: &str) -> bool {
    let b = body.to_ascii_lowercase();
    b.contains("tool") || b.contains("function call")
}

pub fn is_loopback_url(u: &str) -> bool {
    let rest = u.split_once("://").map(|(_, r)| r).unwrap_or(u);
    let host = rest.split(['/', '?']).next().unwrap_or("");
    let host = host.rsplit_once(':').map(|(h, _)| h).unwrap_or(host);
    matches!(host, "127.0.0.1" | "localhost" | "[::1]")
}

fn short_err(e: &reqwest::Error) -> String {
    // reqwest errors can embed the URL; ours never carry the key (it is a
    // header), so this is safe to show.
    let mut s = e.to_string();
    let mut src = std::error::Error::source(e);
    while let Some(inner) = src {
        s.push_str(": ");
        s.push_str(&inner.to_string());
        src = inner.source();
    }
    s.chars().take(300).collect()
}

fn preview(text: &str) -> String {
    let t: String = text.chars().take(300).collect();
    t.replace('\n', " ")
}

/// Auto-pick a model from a provider's listing. Preferences are deliberately
/// simple and visible in Settings; the user can always set one explicitly.
pub fn pick_model(provider: &str, ids: &[String]) -> Option<String> {
    let lower: Vec<(String, String)> = ids.iter().map(|i| (i.clone(), i.to_ascii_lowercase())).collect();
    let bad = |l: &str| {
        ["embed", "image", "tts", "audio", "live", "vision-only", "aqa", "imagen", "veo", "learnlm", "guard"]
            .iter()
            .any(|b| l.contains(b))
    };
    match provider {
        "gemini" => {
            // Prefer the current Flash generation (the free tier's workhorse),
            // never "lite"/"preview" first.
            let mut c: Vec<&(String, String)> = lower
                .iter()
                .filter(|(_, l)| l.contains("gemini") && l.contains("flash") && !bad(l))
                .collect();
            c.sort_by_key(|(_, l)| (l.contains("lite"), l.contains("preview") || l.contains("exp"), std::cmp::Reverse(l.clone())));
            c.first().map(|(i, _)| i.clone()).or_else(|| lower.iter().find(|(_, l)| l.contains("gemini") && !bad(l)).map(|(i, _)| i.clone()))
        }
        "openrouter" => {
            let free: Vec<&(String, String)> = lower.iter().filter(|(_, l)| l.ends_with(":free") && !bad(l)).collect();
            free.iter()
                .find(|(_, l)| l.contains("coder") || l.contains("code"))
                .or_else(|| free.first())
                .map(|(i, _)| i.clone())
        }
        _ => {
            let ok: Vec<&(String, String)> = lower.iter().filter(|(_, l)| !bad(l)).collect();
            ok.iter()
                .find(|(_, l)| l.contains("coder") || l.contains("code"))
                .or_else(|| ok.first())
                .map(|(i, _)| i.clone())
        }
    }
}

/// Turn one OpenAI-shaped assistant message into a Reply.
fn parse_message(message: &Value, with_tools: bool) -> Reply {
    let text = match message.get("content") {
        Some(Value::String(s)) => s.clone(),
        // Some servers return content as an array of parts.
        Some(Value::Array(parts)) => parts
            .iter()
            .filter_map(|p| p.get("text").and_then(Value::as_str))
            .collect::<Vec<_>>()
            .join(""),
        _ => String::new(),
    };
    let mut calls = Vec::new();
    let mut invalid = None;
    if let Some(tcs) = message.get("tool_calls").and_then(Value::as_array) {
        for tc in tcs {
            let name = tc.pointer("/function/name").and_then(Value::as_str).unwrap_or("").to_string();
            let args = tc.pointer("/function/arguments").cloned().unwrap_or(json!({}));
            let input = match args {
                Value::String(s) if s.trim().is_empty() => json!({}),
                Value::String(s) => match serde_json::from_str::<Value>(&s) {
                    Ok(v) => v,
                    Err(e) => {
                        invalid = Some(format!("tool call '{name}' has arguments that are not valid JSON ({e})"));
                        continue;
                    }
                },
                other => other,
            };
            let id = tc
                .get("id")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .unwrap_or_else(next_call_id);
            calls.push(Call { id, name, input });
        }
    }
    if calls.is_empty() && invalid.is_none() && with_tools {
        // Text protocol (or a native model that wrote a fence anyway).
        match textproto::parse_lenient(&text) {
            Parse::Call { tool, input } => calls.push(Call {
                id: next_call_id(),
                name: tool,
                input,
            }),
            Parse::Invalid { reason } => invalid = Some(reason),
            Parse::Done => {}
        }
    }
    Reply {
        text,
        calls,
        invalid,
        input_tokens: 0,
        output_tokens: 0,
        provider: String::new(),
        model: String::new(),
        fallback_from: Vec::new(),
    }
}

/// Unique ids for calls the model did not label (text protocol, or servers
/// that omit `id`). Uniqueness matters: results are matched to calls by id.
fn next_call_id() -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static N: AtomicU64 = AtomicU64::new(0);
    format!("c{}-{}", crate::engine::session::now(), N.fetch_add(1, Ordering::Relaxed))
}

/// FORGE's transcript → OpenAI messages.
///
/// Native mode: assistant turns carry `tool_calls`; results go back as
/// `role: tool` with the matching id. Calls without a result (a pause landed
/// mid-batch) are dropped, and results without a call (old sessions, a
/// compaction boundary) become plain user text — providers reject both.
///
/// Text mode: everything is plain text; native calls from earlier turns are
/// rendered as tool fences so the model sees a consistent protocol.
pub fn wire_messages(msgs: &[Msg], native: bool) -> Vec<Value> {
    let answered: HashSet<&str> = msgs
        .iter()
        .filter(|m| m.role == "tool")
        .filter_map(|m| m.call_id.as_deref())
        .collect();
    let mut out: Vec<Value> = Vec::new();
    let mut open_ids: HashSet<String> = HashSet::new();
    for m in msgs {
        match m.role.as_str() {
            "assistant" => {
                open_ids.clear();
                let calls: Vec<&ToolCallRec> = m
                    .tool_calls
                    .as_ref()
                    .map(|v| v.iter().filter(|c| answered.contains(c.id.as_str())).collect())
                    .unwrap_or_default();
                if native && !calls.is_empty() {
                    for c in &calls {
                        open_ids.insert(c.id.clone());
                    }
                    out.push(json!({
                        "role": "assistant",
                        "content": m.content,
                        "tool_calls": calls.iter().map(|c| json!({
                            "id": c.id,
                            "type": "function",
                            "function": {"name": c.name, "arguments": c.arguments.to_string()},
                        })).collect::<Vec<_>>(),
                    }));
                } else {
                    let mut content = m.content.clone();
                    if !native {
                        for c in &calls {
                            if !content.contains("```tool") {
                                content.push_str(&format!(
                                    "\n```tool\n{}\n```",
                                    json!({"tool": c.name, "input": c.arguments})
                                ));
                            }
                        }
                    }
                    if content.trim().is_empty() {
                        continue;
                    }
                    out.push(json!({"role": "assistant", "content": content}));
                }
            }
            "tool" => {
                let id = m.call_id.clone().unwrap_or_default();
                if native && open_ids.contains(&id) {
                    out.push(json!({"role": "tool", "tool_call_id": id, "content": m.content}));
                } else {
                    out.push(json!({"role": "user", "content": m.content}));
                }
            }
            _ => {
                open_ids.clear();
                out.push(json!({"role": "user", "content": m.content}));
            }
        }
    }
    out
}

// ---------------------------------------------------------------------------
// Persistence
// ---------------------------------------------------------------------------

fn load_settings(path: &std::path::Path) -> Settings {
    let defaults = Settings::default();
    let Ok(text) = std::fs::read_to_string(path) else {
        return defaults;
    };
    let mut s: Settings = serde_json::from_str(&text).unwrap_or(defaults.clone());
    // Presets added in later versions appear at the end, disabled order kept.
    for d in defaults.providers {
        if !s.providers.iter().any(|p| p.id == d.id) {
            s.providers.push(d);
        }
    }
    s
}

fn save_settings(path: &std::path::Path, s: &Settings) -> Result<(), String> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("create {}: {e}", dir.display()))?;
    }
    let text = serde_json::to_string_pretty(s).map_err(|e| e.to_string())?;
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, text).map_err(|e| format!("write {}: {e}", tmp.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600));
    }
    std::fs::rename(&tmp, path).map_err(|e| format!("save {}: {e}", path.display()))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ids(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn picks_gemini_flash_not_lite_or_embedding() {
        let list = ids(&["text-embedding-004", "gemini-9-flash-lite", "gemini-9-flash", "gemini-9-pro", "gemini-9-flash-image"]);
        assert_eq!(pick_model("gemini", &list).as_deref(), Some("gemini-9-flash"));
    }

    #[test]
    fn picks_openrouter_free_coder_first() {
        let list = ids(&["vendor/big-model", "vendor/chat:free", "vendor/thing-coder:free"]);
        assert_eq!(pick_model("openrouter", &list).as_deref(), Some("vendor/thing-coder:free"));
        assert_eq!(pick_model("openrouter", &ids(&["vendor/paid"])), None);
    }

    #[test]
    fn native_message_with_tool_calls() {
        let m = json!({"content": null, "tool_calls": [
            {"id": "x1", "type": "function", "function": {"name": "Read", "arguments": "{\"file_path\":\"a.rs\"}"}}
        ]});
        let r = parse_message(&m, true);
        assert_eq!(r.calls.len(), 1);
        assert_eq!(r.calls[0].id, "x1");
        assert_eq!(r.calls[0].input["file_path"], "a.rs");
        assert!(r.invalid.is_none());
    }

    #[test]
    fn bad_arguments_are_invalid_not_dropped() {
        let m = json!({"tool_calls": [{"id": "x", "function": {"name": "Read", "arguments": "{oops"}}]});
        assert!(parse_message(&m, true).invalid.is_some());
    }

    #[test]
    fn text_fence_is_a_call_and_plain_text_is_final() {
        let m = json!({"content": "Checking.\n```tool\n{\"tool\":\"LS\",\"input\":{}}\n```"});
        assert_eq!(parse_message(&m, true).calls[0].name, "LS");
        let m = json!({"content": "Done — tests pass."});
        let r = parse_message(&m, true);
        assert!(r.calls.is_empty() && r.invalid.is_none());
    }

    #[test]
    fn wire_drops_unanswered_calls_and_orphan_results() {
        let a = Msg::assistant_calls(
            "",
            vec![
                ToolCallRec { id: "a".into(), name: "LS".into(), arguments: json!({}) },
                ToolCallRec { id: "b".into(), name: "LS".into(), arguments: json!({}) },
            ],
        );
        let msgs = vec![
            Msg::user("task"),
            Msg::tool("zz", "Read", "RESULT orphan"),
            a,
            Msg::tool("a", "LS", "RESULT a ok"),
        ];
        let w = wire_messages(&msgs, true);
        assert_eq!(w[1]["role"], "user"); // orphan result → user text
        assert_eq!(w[2]["tool_calls"].as_array().unwrap().len(), 1); // "b" had no result
        assert_eq!(w[3]["role"], "tool");
        assert_eq!(w[3]["tool_call_id"], "a");
    }

    #[test]
    fn wire_text_mode_renders_calls_as_fences() {
        let msgs = vec![
            Msg::user("task"),
            Msg::assistant_calls("", vec![ToolCallRec { id: "a".into(), name: "LS".into(), arguments: json!({}) }]),
            Msg::tool("a", "LS", "RESULT a LS ok"),
        ];
        let w = wire_messages(&msgs, false);
        assert!(w[1]["content"].as_str().unwrap().contains("```tool"));
        assert_eq!(w[2]["role"], "user");
    }

    #[test]
    fn key_hint_never_reveals_key() {
        let p = ProviderCfg {
            id: "gemini".into(),
            enabled: true,
            base_url: GEMINI_BASE.into(),
            api_key: "AIzaSECRETSECRET1234".into(),
            model: String::new(),
            text_tools: false,
        };
        let v = public_view(&p);
        assert!(!v.to_string().contains("SECRETSECRET"));
        assert_eq!(v["key_hint"], "…1234");
    }

    #[test]
    fn loopback_url_check() {
        assert!(is_loopback_url("http://127.0.0.1:11434/v1"));
        assert!(is_loopback_url("http://localhost:1234/v1"));
        assert!(!is_loopback_url("http://192.168.1.5:11434/v1"));
    }
}
