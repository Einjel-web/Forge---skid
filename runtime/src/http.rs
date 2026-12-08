//! Dependency-free HTTP + SSE client to the bridge on 127.0.0.1 (loopback
//! only — no TLS needed, no extra crates). Used by the engine (provider) and
//! the thin client (`forge`).

use std::fmt;

use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};

#[derive(Debug)]
pub struct HttpError(pub String);

impl fmt::Display for HttpError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

impl std::error::Error for HttpError {}

pub type HttpResult<T> = Result<T, HttpError>;

fn parse_base(base: &str) -> HttpResult<(String, u16)> {
    let rest = base
        .strip_prefix("http://")
        .or_else(|| base.strip_prefix("https://"))
        .ok_or_else(|| HttpError(format!("unsupported base url: {base}")))?;
    let (host, port) = match rest.rsplit_once(':') {
        Some((h, p)) if p.chars().all(|c| c.is_ascii_digit()) => (h.to_string(), p.parse().unwrap_or(80)),
        _ => (rest.to_string(), 80),
    };
    Ok((host, port))
}

async fn raw_request(
    base: &str,
    method: &str,
    path: &str,
    body: Option<&str>,
    accept_sse: bool,
) -> HttpResult<(u16, String, Vec<(String, String)>, BufReader<tokio::net::TcpStream>)> {
    let (host, port) = parse_base(base)?;
    let mut stream = tokio::net::TcpStream::connect((host.as_str(), port))
        .await
        .map_err(|e| HttpError(format!("connect {host}:{port}: {e}")))?;
    let mut req = format!("{method} {path} HTTP/1.1\r\nHost: {host}:{port}\r\nConnection: close\r\n");
    if accept_sse {
        req.push_str("Accept: text/event-stream\r\n");
    } else {
        req.push_str("Accept: application/json\r\n");
    }
    if let Some(b) = body {
        req.push_str(&format!("Content-Type: application/json\r\nContent-Length: {}\r\n", b.len()));
    }
    req.push_str("\r\n");
    if let Some(b) = body {
        req.push_str(b);
    }
    stream
        .write_all(req.as_bytes())
        .await
        .map_err(|e| HttpError(format!("write: {e}")))?;

    // Read the header block first.
    let mut reader = BufReader::new(stream);
    let mut head = Vec::new();
    let mut byte = [0u8; 1];
    loop {
        let n = reader.read(&mut byte).await.map_err(|e| HttpError(format!("read: {e}")))?;
        if n == 0 {
            return Err(HttpError("connection closed before headers".into()));
        }
        head.push(byte[0]);
        if head.ends_with(b"\r\n\r\n") {
            break;
        }
        if head.len() > 64 * 1024 {
            return Err(HttpError("header block too large".into()));
        }
    }
    let head_str = String::from_utf8_lossy(&head).to_string();
    let mut lines = head_str.split("\r\n");
    let status_line = lines.next().unwrap_or("");
    let status: u16 = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .ok_or_else(|| HttpError(format!("bad status line: {status_line}")))?;
    let mut headers = Vec::new();
    for l in lines {
        if let Some((k, v)) = l.split_once(':') {
            headers.push((k.trim().to_lowercase(), v.trim().to_string()));
        }
    }
    Ok((status, head_str, headers, reader))
}

/// Simple request with fully-buffered body (Content-Length responses only).
pub async fn request(base: &str, method: &str, path: &str, body: Option<&str>) -> HttpResult<(u16, String)> {
    let (status, _head, headers, mut reader) = raw_request(base, method, path, body, false).await?;
    let mut buf = Vec::new();
    if let Some((_, len)) = headers.iter().find(|(k, _)| k == "content-length") {
        let len: usize = len.parse().unwrap_or(0);
        buf.resize(len, 0);
        let mut read = 0;
        while read < len {
            let n = reader
                .read(&mut buf[read..])
                .await
                .map_err(|e| HttpError(format!("read body: {e}")))?;
            if n == 0 {
                break;
            }
            read += n;
        }
        buf.truncate(read);
    } else {
        reader
            .read_to_end(&mut buf)
            .await
            .map_err(|e| HttpError(format!("read body: {e}")))?;
    }
    Ok((status, String::from_utf8_lossy(&buf).to_string()))
}

pub async fn get(base: &str, path: &str) -> HttpResult<(u16, String)> {
    request(base, "GET", path, None).await
}

pub async fn post(base: &str, path: &str, body: &str) -> HttpResult<(u16, String)> {
    request(base, "POST", path, Some(body)).await
}

/// Consume an SSE response, invoking `on_event(event, data)` per message.
/// Returns the HTTP status; for non-200 the body is returned as the second
/// element (error payloads are JSON, not streams).
pub async fn sse<F>(base: &str, path: &str, body: &str, mut on_event: F) -> HttpResult<(u16, String)>
where
    F: FnMut(&str, &str),
{
    let (status, _head, _headers, mut reader) = raw_request(base, "POST", path, Some(body), true).await?;
    if status != 200 {
        let mut buf = Vec::new();
        let _ = reader.read_to_end(&mut buf).await;
        return Ok((status, String::from_utf8_lossy(&buf).to_string()));
    }
    let mut event = String::from("message");
    let mut data_lines: Vec<String> = Vec::new();
    let mut line = String::new();
    loop {
        line.clear();
        let n = reader
            .read_line(&mut line)
            .await
            .map_err(|e| HttpError(format!("sse read: {e}")))?;
        if n == 0 {
            break;
        }
        let trimmed = line.trim_end();
        if trimmed.is_empty() {
            if !data_lines.is_empty() {
                let data = data_lines.join("\n");
                on_event(&event, &data);
                data_lines.clear();
            }
            event = "message".into();
            continue;
        }
        if let Some(e) = trimmed.strip_prefix("event:") {
            event = e.trim().to_string();
        } else if let Some(d) = trimmed.strip_prefix("data:") {
            data_lines.push(d.trim_start().to_string());
        }
    }
    Ok((200, String::new()))
}

// ---------------------------------------------------------------------------
// Blocking variants for the thin client (std threads — no async runtime in
// `forge`'s main).
// ---------------------------------------------------------------------------

use std::io::{Read, Write};
use std::net::TcpStream;

pub fn blocking_get(base: &str, path: &str) -> HttpResult<String> {
    let (status, body) = blocking_request(base, "GET", path, None)?;
    if (200..300).contains(&status) {
        Ok(body)
    } else {
        Err(HttpError(format!("HTTP {status}: {body}")))
    }
}

pub fn blocking_request(base: &str, method: &str, path: &str, body: Option<&str>) -> HttpResult<(u16, String)> {
    let (host, port) = parse_base(base)?;
    let mut stream =
        TcpStream::connect((host.as_str(), port)).map_err(|e| HttpError(format!("connect: {e}")))?;
    let mut req = format!("{method} {path} HTTP/1.1\r\nHost: {host}:{port}\r\nConnection: close\r\nAccept: application/json\r\n");
    if let Some(b) = body {
        req.push_str(&format!("Content-Type: application/json\r\nContent-Length: {}\r\n", b.len()));
    }
    req.push_str("\r\n");
    if let Some(b) = body {
        req.push_str(b);
    }
    stream
        .write_all(req.as_bytes())
        .map_err(|e| HttpError(format!("write: {e}")))?;
    let mut buf = Vec::new();
    stream
        .read_to_end(&mut buf)
        .map_err(|e| HttpError(format!("read: {e}")))?;
    let text = String::from_utf8_lossy(&buf).to_string();
    let (head, body) = text.split_once("\r\n\r\n").unwrap_or((text.as_str(), ""));
    let status = head
        .lines()
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|s| s.parse::<u16>().ok())
        .unwrap_or(0);
    // Minimal chunked handling.
    let body = if head.to_lowercase().contains("transfer-encoding: chunked") {
        decode_chunked(body)
    } else {
        body.to_string()
    };
    Ok((status, body))
}

fn decode_chunked(input: &str) -> String {
    let mut out = String::new();
    let mut rest = input;
    loop {
        let Some((size_line, after)) = rest.split_once("\r\n") else { break };
        let size = size_line.trim().split(';').next().unwrap_or("").len();
        let size_hex = size_line.trim().split(';').next().unwrap_or("");
        let size_val = usize::from_str_radix(size_hex, 16).unwrap_or(0);
        let _ = size;
        if size_val == 0 {
            break;
        }
        if after.len() < size_val {
            out.push_str(after);
            break;
        }
        out.push_str(&after[..size_val]);
        rest = after.get(size_val + 2..).unwrap_or("");
    }
    out
}
