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

/// Simple request with fully-buffered body. Handles Content-Length AND
/// `Transfer-Encoding: chunked` — the bridge's node adapter strips
/// content-length, so Node chunked-encodes every non-streaming response;
/// without this decode the guardian parsed raw chunk-hex as JSON
/// ("expected value at line 1 column 1") and killed a healthy bridge.
pub async fn request(base: &str, method: &str, path: &str, body: Option<&str>) -> HttpResult<(u16, String)> {
    let (status, _head, headers, mut reader) = raw_request(base, method, path, body, false).await?;
    let chunked = headers
        .iter()
        .any(|(k, v)| k == "transfer-encoding" && v.to_ascii_lowercase().contains("chunked"));
    let mut buf = Vec::new();
    if !chunked {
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
    } else {
        reader
            .read_to_end(&mut buf)
            .await
            .map_err(|e| HttpError(format!("read body: {e}")))?;
    }
    let text = String::from_utf8_lossy(&buf).to_string();
    Ok((status, if chunked { decode_chunked(&text) } else { text }))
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
    let (status, _head, headers, raw) = raw_request(base, "POST", path, Some(body), true).await?;
    // SSE from the bridge is chunked too (same adapter) — decode on the fly,
    // line framing must see DECODED bytes or chunk sizes corrupt events.
    let chunked = headers
        .iter()
        .any(|(k, v)| k == "transfer-encoding" && v.to_ascii_lowercase().contains("chunked"));
    let stream: Box<dyn tokio::io::AsyncRead + Unpin + Send> = if chunked {
        Box::new(ChunkedDecoder::new(raw))
    } else {
        Box::new(raw)
    };
    let mut reader = BufReader::new(stream);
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
    let bytes = input.as_bytes();
    let mut out: Vec<u8> = Vec::new();
    let mut pos = 0usize;
    loop {
        let Some(rel) = bytes[pos..].windows(2).position(|w| w == b"\r\n") else {
            break;
        };
        let size_line = &bytes[pos..pos + rel];
        let after = pos + rel + 2;
        let size_str = String::from_utf8_lossy(size_line);
        let size_hex = size_str.trim().split(';').next().unwrap_or("").trim();
        let Ok(size_val) = usize::from_str_radix(size_hex, 16) else {
            break;
        };
        if size_val == 0 {
            break;
        }
        if after + size_val > bytes.len() {
            out.extend_from_slice(&bytes[after..]);
            break;
        }
        out.extend_from_slice(&bytes[after..after + size_val]);
        pos = after + size_val;
        if bytes.get(pos..pos + 2) == Some(b"\r\n") {
            pos += 2;
        } else if bytes.get(pos..pos + 1) == Some(b"\n") {
            pos += 1;
        }
    }
    String::from_utf8_lossy(&out).to_string()
}

/// Streaming decoder for `Transfer-Encoding: chunked` responses — lets SSE
/// keep its live line framing while the wire carries chunk headers.
enum ChunkState {
    Size,
    Data,
    Cr,
    Lf,
    Trailer,
    Done,
}

struct ChunkedDecoder<R> {
    inner: R,
    state: ChunkState,
    remaining: usize,
    line: Vec<u8>,
}

impl<R> ChunkedDecoder<R> {
    fn new(inner: R) -> Self {
        Self {
            inner,
            state: ChunkState::Size,
            remaining: 0,
            line: Vec::new(),
        }
    }
}

impl<R: tokio::io::AsyncRead + Unpin> tokio::io::AsyncRead for ChunkedDecoder<R> {
    fn poll_read(
        self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &mut tokio::io::ReadBuf<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        use std::pin::Pin;
        let this = self.get_mut();
        loop {
            match this.state {
                ChunkState::Done => return std::task::Poll::Ready(Ok(())),
                ChunkState::Size | ChunkState::Cr | ChunkState::Lf | ChunkState::Trailer => {
                    // Byte-at-a-time control states (served from BufReader's
                    // buffer — cheap).
                    let mut one = [0u8; 1];
                    let mut tmp = tokio::io::ReadBuf::new(&mut one);
                    match Pin::new(&mut this.inner).poll_read(cx, &mut tmp) {
                        std::task::Poll::Pending => return std::task::Poll::Pending,
                        std::task::Poll::Ready(Err(e)) => {
                            return std::task::Poll::Ready(Err(e))
                        }
                        std::task::Poll::Ready(Ok(())) => {
                            if tmp.filled().is_empty() {
                                // EOF: treat as end of stream (tolerate servers
                                // that omit the final empty line).
                                this.state = ChunkState::Done;
                                if matches!(this.state, ChunkState::Done) {
                                    return std::task::Poll::Ready(Ok(()));
                                }
                            }
                            let b = tmp.filled()[0];
                            match this.state {
                                ChunkState::Size => {
                                    if b == b'\n' {
                                        let line = std::mem::take(&mut this.line);
                                        let s = String::from_utf8_lossy(&line);
                                        let s = s.trim();
                                        let hex = s.split(';').next().unwrap_or("").trim();
                                        match usize::from_str_radix(hex, 16) {
                                            Ok(0) => this.state = ChunkState::Trailer,
                                            Ok(n) => {
                                                this.remaining = n;
                                                this.state = ChunkState::Data;
                                            }
                                            Err(_) => {
                                                return std::task::Poll::Ready(Err(
                                                    std::io::Error::new(
                                                        std::io::ErrorKind::InvalidData,
                                                        format!("bad chunk size line: {s}"),
                                                    ),
                                                ));
                                            }
                                        }
                                    } else {
                                        if this.line.len() > 1024 {
                                            return std::task::Poll::Ready(Err(
                                                std::io::Error::new(
                                                    std::io::ErrorKind::InvalidData,
                                                    "chunk size line too long",
                                                ),
                                            ));
                                        }
                                        this.line.push(b);
                                    }
                                }
                                ChunkState::Cr => {
                                    this.state = ChunkState::Lf;
                                }
                                ChunkState::Lf => {
                                    this.state = ChunkState::Size;
                                }
                                ChunkState::Trailer => {
                                    if b == b'\n' {
                                        let line = std::mem::take(&mut this.line);
                                        if line == b"\r\n" || line.is_empty() {
                                            this.state = ChunkState::Done;
                                        }
                                        // else: a trailer line — ignore, continue
                                    } else {
                                        this.line.push(b);
                                        if this.line.len() > 8192 {
                                            this.state = ChunkState::Done;
                                        }
                                    }
                                }
                                _ => unreachable!(),
                            }
                        }
                    }
                }
                ChunkState::Data => {
                    if this.remaining == 0 {
                        this.state = ChunkState::Cr;
                        continue;
                    }
                    let before = buf.filled().len();
                    match Pin::new(&mut this.inner).poll_read(cx, buf) {
                        std::task::Poll::Pending => return std::task::Poll::Pending,
                        std::task::Poll::Ready(Err(e)) => {
                            return std::task::Poll::Ready(Err(e))
                        }
                        std::task::Poll::Ready(Ok(())) => {
                            let n = buf.filled().len() - before;
                            if n == 0 {
                                // truncated chunk — end cleanly, never hang
                                this.state = ChunkState::Done;
                                return std::task::Poll::Ready(Ok(()));
                            }
                            this.remaining = this.remaining.saturating_sub(n);
                            if this.remaining == 0 {
                                this.state = ChunkState::Cr;
                            }
                            return std::task::Poll::Ready(Ok(()));
                        }
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chunked_plain() {
        assert_eq!(decode_chunked("5\r\nhello\r\n0\r\n\r\n"), "hello");
    }

    #[test]
    fn chunked_multi_and_ext() {
        let raw = "6;foo=bar\r\nabc123\r\n3\r\nxyz\r\n0\r\n\r\n";
        assert_eq!(decode_chunked(raw), "abc123xyz");
    }

    #[test]
    fn chunked_hex_size_starting_with_letter() {
        // The exact field failure shape: first body byte was a hex digit.
        let body = r#"{"ok":true,"service":"forge-bridge"}"#;
        let raw = format!("{:x}\r\n{body}\r\n0\r\n\r\n", body.len());
        let decoded = decode_chunked(&raw);
        assert!(serde_json::from_str::<serde_json::Value>(&decoded).is_ok());
    }

    #[test]
    fn chunked_utf8_multibyte() {
        let body = "héllo — wörld";
        // Chunk sizes are HEX (the test itself caught a decimal size line —
        // the decoder was right, the fixture was wrong).
        let raw = format!("{:x}\r\n{body}\r\n0\r\n\r\n", body.len());
        assert_eq!(decode_chunked(&raw), body);
    }

    async fn serve_once(response: String) -> (String, tokio::task::JoinHandle<()>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let handle = tokio::spawn(async move {
            if let Ok((mut sock, _)) = listener.accept().await {
                let mut buf = [0u8; 4096];
                let _ = sock.read(&mut buf).await;
                let _ = sock.write_all(response.as_bytes()).await;
            }
        });
        (format!("http://{addr}"), handle)
    }

    #[tokio::test]
    async fn get_decodes_chunked_json_like_the_bridge() {
        let json = r#"{"ok":true,"service":"forge-bridge","version":"test"}"#;
        let chunk = format!("{:x}\r\n{json}\r\n0\r\n\r\n", json.len());
        let resp = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n{chunk}"
        );
        let (base, h) = serve_once(resp).await;
        let (status, body) = get(&base, "/health").await.unwrap();
        let _ = h.await;
        assert_eq!(status, 200);
        let v: serde_json::Value = serde_json::from_str(&body)
            .unwrap_or_else(|e| panic!("body not JSON ({e}): {body:?}"));
        assert_eq!(v["service"], "forge-bridge");
    }

    #[tokio::test]
    async fn sse_decodes_chunked_stream() {
        // Two events, each in its own chunk — line framing must survive.
        let e1 = "event: message\ndata: {\"a\":1}\n\n";
        let e2 = "event: done\ndata: {\"b\":2}\n\n";
        let framed = format!(
            "{:x}\r\n{e1}\r\n{:x}\r\n{e2}\r\n0\r\n\r\n",
            e1.len(),
            e2.len()
        );
        let resp = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n{framed}"
        );
        let (base, h) = serve_once(resp).await;
        let mut events: Vec<(String, String)> = Vec::new();
        let (status, _) = sse(&base, "/v1/chat/completions", "{}", |ev, data| {
            events.push((ev.to_string(), data.to_string()))
        })
        .await
        .unwrap();
        let _ = h.await;
        assert_eq!(status, 200);
        assert_eq!(events.len(), 2, "events: {events:?}");
        assert_eq!(events[0].0, "message");
        assert_eq!(events[0].1, r#"{"a":1}"#);
        assert_eq!(events[1].0, "done");
        assert_eq!(events[1].1, r#"{"b":2}"#);
    }
}
