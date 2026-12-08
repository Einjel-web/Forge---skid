//! Thin client (§3/cli): `forge -p`, `forge --continue/--resume`,
//! `forge doctor`, `forge cost`. Talks only to 127.0.0.1; reports token
//! counts — never currency (§0.3).

use std::io::{BufRead, BufReader};
use std::net::TcpStream;
use std::process::ExitCode;
use std::time::Duration;

use serde_json::{json, Value};

use crate::http;

fn parse_base(base: &str) -> Result<(String, u16), String> {
    let rest = base
        .strip_prefix("http://")
        .ok_or_else(|| format!("unsupported base: {base}"))?;
    let (h, p) = match rest.rsplit_once(':') {
        Some((h, p)) if p.chars().all(|c| c.is_ascii_digit()) => (h.to_string(), p.parse().unwrap_or(80)),
        _ => (rest.to_string(), 80u16),
    };
    Ok((h, p))
}

/// Stream /events?session=<id> on stdout until a terminal event; returns the
/// exit code. `stream_json` prints raw event lines (§5.5 stream-json).
fn stream_events(base: &str, session: &str, stream_json: bool) -> ExitCode {
    let Ok((host, port)) = parse_base(base) else {
        eprintln!("forge: bad runtime base {base}");
        return ExitCode::from(1);
    };
    let path = format!("/events?session={session}");
    let Ok(stream) = TcpStream::connect((host.as_str(), port)) else {
        eprintln!("forge: runtime not reachable at {base}");
        return ExitCode::from(1);
    };
    let _ = stream.set_read_timeout(Some(Duration::from_secs(600)));
    let mut writer = match stream.try_clone() {
        Ok(w) => w,
        Err(e) => {
            eprintln!("forge: stream clone: {e}");
            return ExitCode::from(1);
        }
    };
    use std::io::Write;
    let req = format!("GET {path} HTTP/1.1\r\nHost: {host}:{port}\r\nAccept: text/event-stream\r\nConnection: close\r\n\r\n");
    if writer.write_all(req.as_bytes()).is_err() {
        eprintln!("forge: stream request failed");
        return ExitCode::from(1);
    }
    let mut reader = BufReader::new(stream);
    // Skip headers.
    let mut line = String::new();
    loop {
        line.clear();
        if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
            break;
        }
    }
    let mut terminal: Option<ExitCode> = None;
    let mut data_buf: Vec<String> = Vec::new();
    loop {
        line.clear();
        let n = match reader.read_line(&mut line) {
            Ok(n) => n,
            Err(_) => break,
        };
        if n == 0 {
            break;
        }
        let t = line.trim_end();
        if t.is_empty() {
            if !data_buf.is_empty() {
                let data = data_buf.join("\n");
                data_buf.clear();
                if stream_json {
                    println!("{data}");
                } else if let Ok(v) = serde_json::from_str::<Value>(&data) {
                    render(&v);
                    if v["type"] == "done" {
                        terminal = Some(ExitCode::SUCCESS);
                    } else if v["type"] == "paused" {
                        terminal = Some(ExitCode::from(3));
                    } else if v["type"] == "error" {
                        terminal = Some(ExitCode::from(1));
                    }
                }
                // stream-json: keep going until done/paused/error too.
                if stream_json {
                    if let Ok(v) = serde_json::from_str::<Value>(&data) {
                        if v["type"] == "done" {
                            terminal = Some(ExitCode::SUCCESS);
                        } else if v["type"] == "paused" {
                            terminal = Some(ExitCode::from(3));
                        } else if v["type"] == "error" {
                            terminal = Some(ExitCode::from(1));
                        }
                    }
                }
            }
            continue;
        }
        if let Some(d) = t.strip_prefix("data:") {
            data_buf.push(d.trim_start().to_string());
        }
    }
    terminal.unwrap_or(ExitCode::from(1))
}

fn render(v: &Value) {
    match v["type"].as_str().unwrap_or("") {
        "delta" => {
            print!("{}", v["text"].as_str().unwrap_or(""));
            use std::io::Write;
            let _ = std::io::stdout().flush();
        }
        "message" => {
            let msg = &v["msg"];
            let role = msg["role"].as_str().unwrap_or("?");
            let content = msg["content"].as_str().unwrap_or("");
            if role == "assistant" && !content.trim().is_empty() {
                println!("\n[assistant] {content}");
            } else if role == "tool" {
                println!("[{}] {}", msg["tool"].as_str().unwrap_or("tool"), content);
            } else if role == "user" && content.starts_with("RESULT ") {
                println!("[result] {content}");
            }
        }
        "permission" => {
            println!(
                "\n[permission] {} ({}) — decide in the UI or POST /permission",
                v["tool"].as_str().unwrap_or("?"),
                v["class"].as_str().unwrap_or("?")
            );
        }
        "paused" => println!("\n[paused] {}", v["reason"].as_str().unwrap_or("")),
        "done" => println!("\n[done]"),
        "tokens" => println!(
            "[tokens +{} in / +{} out est]",
            v["in"].as_u64().unwrap_or(0),
            v["out"].as_u64().unwrap_or(0)
        ),
        "status" => {
            let st = &v["status"];
            if let Some(state) = st["state"].as_str() {
                println!("[status] {state}");
            }
        }
        _ => {}
    }
}

pub fn run_task(base: &str, task: &str, args: &[String]) -> ExitCode {
    let stream_json = args
        .windows(2)
        .any(|w| w[0] == "--output-format" && w[1] == "stream-json");
    let mode = args
        .windows(2)
        .find(|w| w[0] == "--permission-mode")
        .map(|w| w[1].clone())
        .unwrap_or_else(|| "default".into());
    let workspace = args
        .windows(2)
        .find(|w| w[0] == "--add-dir")
        .map(|w| w[1].clone());

    let body = json!({
        "task": task,
        "mode": mode,
        "workspace": workspace,
        "title": task.chars().take(60).collect::<String>(),
    });
    let (status, text) = match http::blocking_request(base, "POST", "/sessions", Some(&body.to_string())) {
        Ok(r) => r,
        Err(e) => {
            eprintln!("forge: runtime error: {e}");
            return ExitCode::from(1);
        }
    };
    if status != 200 {
        eprintln!("forge: HTTP {status}: {text}");
        return ExitCode::from(1);
    }
    let id = serde_json::from_str::<Value>(&text)
        .ok()
        .and_then(|v| v["id"].as_str().map(str::to_string))
        .unwrap_or_default();
    if id.is_empty() {
        eprintln!("forge: no session id in response: {text}");
        return ExitCode::from(1);
    }
    if !stream_json {
        println!("[session {id}]");
    }
    let code = stream_events(base, &id, stream_json);
    print_summary(base, &id);
    code
}

pub fn resume(base: &str, id: Option<&str>) -> ExitCode {
    let sid = match id {
        Some(s) => s.to_string(),
        None => {
            // --continue: most recently updated session.
            // blocking_get already fails on non-2xx — no status tuple here.
            let Ok(text) = http::blocking_get(base, "/sessions") else {
                eprintln!("forge: cannot list sessions — is forge-runtime running?");
                return ExitCode::from(1);
            };
            let v: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
            v["sessions"]
                .as_array()
                .and_then(|a| a.first())
                .and_then(|s| s["id"].as_str())
                .map(str::to_string)
                .unwrap_or_default()
        }
    };
    if sid.is_empty() {
        eprintln!("forge: no previous session to continue");
        return ExitCode::from(1);
    }
    let (status, text) = match http::blocking_request(base, "POST", &format!("/sessions/{sid}/resume"), Some("{}")) {
        Ok(r) => r,
        Err(e) => {
            eprintln!("forge: {e}");
            return ExitCode::from(1);
        }
    };
    if status != 200 {
        eprintln!("forge: resume HTTP {status}: {text}");
        return ExitCode::from(1);
    }
    println!("[resumed {sid}]");
    let code = stream_events(base, &sid, false);
    print_summary(base, &sid);
    code
}

fn print_summary(base: &str, id: &str) {
    if let Ok(text) = http::blocking_get(base, &format!("/cost?session={id}")) {
        if let Ok(v) = serde_json::from_str::<Value>(&text) {
            println!(
                "[tokens est: {} in / {} out]",
                v["tokens_in_est"].as_u64().unwrap_or(0),
                v["tokens_out_est"].as_u64().unwrap_or(0)
            );
        }
    }
}
