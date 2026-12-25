use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{watch, Semaphore};

use crate::mcp::protocol::{
    handle_jsonrpc_payload, jsonrpc_error, JSONRPC_PARSE_ERROR,
};
use crate::mcp::McpSharedState;

const MAX_HEADER_BYTES: usize = 32 * 1024;
const MAX_CHUNK_LINE_BYTES: usize = 4 * 1024;
const MAX_TRAILER_BYTES: usize = 16 * 1024;
const MAX_BODY_BYTES: usize = 4 * 1024 * 1024;
const MAX_CONCURRENT_CONNECTIONS: usize = 64;
const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);
const HANDLE_TIMEOUT: Duration = Duration::from_secs(60);
const KEEP_ALIVE_IDLE_TIMEOUT: Duration = Duration::from_secs(15);

struct HttpRequest {
    method: String,
    path: String,
    version: String,
    headers: HashMap<String, String>,
    body: Vec<u8>,
}

struct HttpResponse {
    status_code: u16,
    reason: &'static str,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

impl HttpResponse {
    fn json(status_code: u16, reason: &'static str, body: String) -> Self {
        Self {
            status_code,
            reason,
            headers: vec![(
                "Content-Type".to_string(),
                "application/json; charset=utf-8".to_string(),
            )],
            body: body.into_bytes(),
        }
    }

    fn empty(status_code: u16, reason: &'static str) -> Self {
        Self {
            status_code,
            reason,
            headers: Vec::new(),
            body: Vec::new(),
        }
    }

    fn text(status_code: u16, reason: &'static str, body: &str) -> Self {
        Self {
            status_code,
            reason,
            headers: vec![(
                "Content-Type".to_string(),
                "text/plain; charset=utf-8".to_string(),
            )],
            body: body.as_bytes().to_vec(),
        }
    }

    fn with_header(mut self, name: impl Into<String>, value: impl Into<String>) -> Self {
        self.headers.push((name.into(), value.into()));
        self
    }
}

pub async fn serve(
    listener: TcpListener,
    state: Arc<McpSharedState>,
    mut shutdown_rx: watch::Receiver<bool>,
) {
    let conn_limit = Arc::new(Semaphore::new(MAX_CONCURRENT_CONNECTIONS));

    loop {
        if *shutdown_rx.borrow() {
            break;
        }
        tokio::select! {
            _ = shutdown_rx.changed() => {
                if *shutdown_rx.borrow() {
                    break;
                }
            }
            accepted = listener.accept() => {
                match accepted {
                    Ok((stream, _peer)) => {
                        let Ok(permit) = Arc::clone(&conn_limit).try_acquire_owned() else {
                            tracing::warn!("MCP connection limit reached; dropping incoming socket");
                            drop(stream);
                            continue;
                        };
                        let st = Arc::clone(&state);
                        let conn_shutdown = shutdown_rx.clone();
                        tokio::spawn(async move {
                            let _permit = permit;
                            handle_connection(stream, st, conn_shutdown).await;
                        });
                    }
                    Err(e) => {
                        tracing::warn!(error = %e, "MCP listener accept failed");
                        tokio::time::sleep(Duration::from_millis(50)).await;
                    }
                }
            }
        }
    }
}

async fn handle_connection(
    stream: TcpStream,
    state: Arc<McpSharedState>,
    shutdown_rx: watch::Receiver<bool>,
) {
    let _ = stream.set_nodelay(true);
    handle_stream(stream, state, shutdown_rx).await;
}

async fn handle_stream<S: AsyncRead + AsyncWrite + Unpin>(
    stream: S,
    state: Arc<McpSharedState>,
    mut shutdown_rx: watch::Receiver<bool>,
) {
    let mut reader = BufReader::new(stream);
    let mut is_first = true;

    loop {
        if *shutdown_rx.borrow() {
            break;
        }
        let timeout = if is_first {
            REQUEST_TIMEOUT
        } else {
            KEEP_ALIVE_IDLE_TIMEOUT
        };
        is_first = false;

        let read_res = tokio::select! {
            _ = shutdown_rx.changed() => {
                if *shutdown_rx.borrow() {
                    break;
                }
                continue;
            }
            res = tokio::time::timeout(timeout, read_http_request(&mut reader)) => res,
        };
        let req = match read_res {
            Ok(Ok(Some(req))) => req,
            Ok(Ok(None)) => break,
            Ok(Err(ReadError::PayloadTooLarge)) => {
                let resp = HttpResponse::text(413, "Payload Too Large", "Request body too large");
                let _ = write_http_response(reader.get_mut(), &resp, true).await;
                break;
            }
            Ok(Err(ReadError::BadRequest(msg))) => {
                let resp = HttpResponse::text(400, "Bad Request", &msg);
                let _ = write_http_response(reader.get_mut(), &resp, true).await;
                break;
            }
            Ok(Err(ReadError::Io)) | Err(_) => break,
        };

        let header_close = req.headers.get("connection").is_some_and(|v| {
            v.split(',')
                .any(|tok| tok.trim().eq_ignore_ascii_case("close"))
        });
        let header_keep_alive = req.headers.get("connection").is_some_and(|v| {
            v.split(',')
                .any(|tok| tok.trim().eq_ignore_ascii_case("keep-alive"))
        });
        let close_after = header_close || (req.version == "HTTP/1.0" && !header_keep_alive);

        let resp = tokio::select! {
            _ = shutdown_rx.changed() => {
                if *shutdown_rx.borrow() {
                    break;
                }
                HttpResponse::text(503, "Service Unavailable", "MCP server shutting down")
            }
            res = tokio::time::timeout(HANDLE_TIMEOUT, route_request(&state, &req)) => {
                match res {
                    Ok(r) => r,
                    Err(_) => HttpResponse::text(504, "Gateway Timeout", "MCP request timed out"),
                }
            }
        };

        let write_res = tokio::time::timeout(
            REQUEST_TIMEOUT,
            write_http_response(reader.get_mut(), &resp, close_after),
        )
        .await;
        if !matches!(write_res, Ok(Ok(()))) {
            break;
        }
        if close_after {
            break;
        }
    }
}

async fn route_request(state: &Arc<McpSharedState>, req: &HttpRequest) -> HttpResponse {
    match req.headers.get("host") {
        Some(host) => {
            if !is_allowed_localhost_host(host) {
                return HttpResponse::text(403, "Forbidden", "Forbidden Host header");
            }
        }
        None if req.version == "HTTP/1.1" => {
            return HttpResponse::text(400, "Bad Request", "Missing required Host header");
        }
        None => {}
    }

    let validated_origin = match req.headers.get("origin") {
        Some(origin) => {
            if let Some(canonical) = parse_allowed_localhost_origin(origin) {
                Some(canonical)
            } else {
                return HttpResponse::text(403, "Forbidden", "Forbidden Origin header");
            }
        }
        None => None,
    };

    let path = req.path.split('?').next().unwrap_or(&req.path);
    let mut resp = match (req.method.as_str(), path) {
        ("OPTIONS", "/mcp" | "/mcp/") => HttpResponse::empty(204, "No Content")
            .with_header("Allow", "POST, DELETE, OPTIONS"),
        ("GET", "/health") => HttpResponse::json(
            200,
            "OK",
            serde_json::json!({
                "status": "ok",
                "service": "rumo-mcp",
                "version": env!("CARGO_PKG_VERSION"),
            })
            .to_string(),
        ),
        ("GET", "/mcp" | "/mcp/") => {
            let wants_sse = req
                .headers
                .get("accept")
                .is_some_and(|v| v.to_ascii_lowercase().contains("text/event-stream"));
            if wants_sse {
                HttpResponse::text(
                    405,
                    "Method Not Allowed",
                    "Rumo MCP is running. SSE stream is not offered on GET /mcp; use POST /mcp (Streamable HTTP).",
                )
                .with_header("Allow", "POST, DELETE, OPTIONS")
            } else {
                HttpResponse::text(
                    200,
                    "OK",
                    "Rumo MCP is running. Connect your MCP client via POST /mcp (Streamable HTTP).",
                )
            }
        }
        ("DELETE", "/mcp" | "/mcp/") => HttpResponse::empty(200, "OK"),
        ("POST", "/mcp" | "/mcp/") => handle_mcp_post(state, &req.body).await,
        _ => HttpResponse::text(404, "Not Found", "Not Found (MCP endpoint is POST /mcp)"),
    };

    if let Some(origin) = validated_origin {
        resp = resp
            .with_header("Access-Control-Allow-Origin", origin)
            .with_header("Vary", "Origin")
            .with_header("Access-Control-Allow-Methods", "POST, GET, DELETE, OPTIONS")
            .with_header(
                "Access-Control-Allow-Headers",
                "Content-Type, Accept, MCP-Protocol-Version, Mcp-Session-Id",
            )
            .with_header(
                "Access-Control-Expose-Headers",
                "MCP-Protocol-Version, Mcp-Session-Id",
            );
    }

    resp
}

async fn handle_mcp_post(state: &Arc<McpSharedState>, body: &[u8]) -> HttpResponse {
    let payload: serde_json::Value = match serde_json::from_slice(body) {
        Ok(v) => v,
        Err(e) => {
            let err_json = jsonrpc_error(
                serde_json::Value::Null,
                JSONRPC_PARSE_ERROR,
                &format!("Parse error: {e}"),
            );
            return HttpResponse::json(400, "Bad Request", err_json.to_string());
        }
    };

    match handle_jsonrpc_payload(state, payload).await {
        Some(resp_val) => HttpResponse::json(200, "OK", resp_val.to_string()),
        None => HttpResponse::empty(202, "Accepted"),
    }
}

fn is_valid_port_str(port: &str) -> bool {
    !port.is_empty()
        && port.bytes().all(|b| b.is_ascii_digit())
        && port.parse::<u16>().is_ok_and(|p| p >= 1)
}

pub fn is_allowed_localhost_host(host_header: &str) -> bool {
    let h = host_header.trim();
    if h.is_empty()
        || h.bytes()
            .any(|b| b < 0x20 || b == 0x7F || b.is_ascii_whitespace())
    {
        return false;
    }

    if let Some(rest) = h.strip_prefix('[') {
        let Some((ipv6, suffix)) = rest.split_once(']') else {
            return false;
        };
        if ipv6 != "::1" {
            return false;
        }
        return suffix.is_empty()
            || suffix
                .strip_prefix(':')
                .is_some_and(is_valid_port_str);
    }

    let (host_only, port_ok) = match h.split_once(':') {
        Some((host, port)) => (host, is_valid_port_str(port)),
        None => (h, true),
    };
    port_ok && (host_only.eq_ignore_ascii_case("localhost") || host_only == "127.0.0.1")
}

fn parse_allowed_localhost_origin(origin: &str) -> Option<String> {
    let trimmed = origin.trim();
    if trimmed.bytes().any(|b| b < 0x20 || b == 0x7F) {
        return None;
    }
    let (scheme, rest) = if trimmed.len() >= 7 && trimmed[..7].eq_ignore_ascii_case("http://") {
        ("http://", &trimmed[7..])
    } else if trimmed.len() >= 8 && trimmed[..8].eq_ignore_ascii_case("https://") {
        ("https://", &trimmed[8..])
    } else {
        return None;
    };
    if rest.is_empty() || rest.contains(['/', '?', '#', '@']) {
        return None;
    }
    if !is_allowed_localhost_host(rest) {
        return None;
    }
    Some(format!("{scheme}{rest}"))
}

#[cfg(test)]
pub fn is_allowed_localhost_origin(origin: &str) -> bool {
    parse_allowed_localhost_origin(origin).is_some()
}

enum ReadError {
    BadRequest(String),
    PayloadTooLarge,
    Io,
}

fn contains_ctl_bytes(s: &str) -> bool {
    s.bytes().any(|b| (b < 0x20 && b != b'\t') || b == 0x7F)
}

async fn read_line_bounded<R: AsyncBufReadExt + Unpin>(
    reader: &mut R,
    max_bytes: usize,
) -> Result<Option<String>, ReadError> {
    let mut buf = Vec::with_capacity(max_bytes.min(256));
    loop {
        let available = reader.fill_buf().await.map_err(|_| ReadError::Io)?;
        if available.is_empty() {
            if buf.is_empty() {
                return Ok(None);
            }
            break;
        }
        if let Some(nl_pos) = available.iter().position(|&b| b == b'\n') {
            let take = nl_pos + 1;
            if buf.len() + take > max_bytes {
                return Err(ReadError::BadRequest("Header or line too large".into()));
            }
            buf.extend_from_slice(&available[..take]);
            reader.consume(take);
            break;
        } else {
            let avail_len = available.len();
            if buf.len() + avail_len > max_bytes {
                return Err(ReadError::BadRequest("Header or line too large".into()));
            }
            buf.extend_from_slice(available);
            reader.consume(avail_len);
        }
    }
    String::from_utf8(buf).map(Some).map_err(|_| ReadError::BadRequest("Invalid UTF-8 in HTTP headers".into()))
}

async fn read_http_request<S: AsyncRead + AsyncWrite + Unpin>(
    reader: &mut BufReader<S>,
) -> Result<Option<HttpRequest>, ReadError> {
    let Some(request_line) = read_line_bounded(reader, MAX_HEADER_BYTES).await? else {
        return Ok(None);
    };
    let mut header_bytes = request_line.len();
    let line = request_line
        .strip_suffix("\r\n")
        .or_else(|| request_line.strip_suffix('\n'))
        .unwrap_or(&request_line);
    if contains_ctl_bytes(line) {
        return Err(ReadError::BadRequest("Invalid control char in request line".into()));
    }

    let mut parts = line.split_whitespace();
    let Some(method) = parts.next() else {
        return Err(ReadError::BadRequest("Empty request line".into()));
    };
    let Some(path) = parts.next() else {
        return Err(ReadError::BadRequest("Missing request target".into()));
    };
    let Some(version) = parts.next() else {
        return Err(ReadError::BadRequest("Missing HTTP version".into()));
    };
    if parts.next().is_some() {
        return Err(ReadError::BadRequest("Unexpected extra tokens in request line".into()));
    }
    if version != "HTTP/1.1" && version != "HTTP/1.0" {
        return Err(ReadError::BadRequest("Unsupported HTTP version".into()));
    }

    let mut headers: HashMap<String, String> = HashMap::new();
    loop {
        let remaining = MAX_HEADER_BYTES.saturating_sub(header_bytes);
        if remaining == 0 {
            return Err(ReadError::BadRequest("Headers too large".into()));
        }
        let Some(hline) = read_line_bounded(reader, remaining).await? else {
            return Err(ReadError::BadRequest("Unexpected EOF in headers".into()));
        };
        header_bytes += hline.len();
        let trimmed = hline
            .strip_suffix("\r\n")
            .or_else(|| hline.strip_suffix('\n'))
            .unwrap_or(&hline);
        if trimmed.is_empty() {
            break;
        }
        if contains_ctl_bytes(trimmed) {
            return Err(ReadError::BadRequest("Invalid control char in header".into()));
        }
        let Some((raw_k, raw_v)) = trimmed.split_once(':') else {
            return Err(ReadError::BadRequest("Malformed header line".into()));
        };
        if raw_k.is_empty() || raw_k.bytes().any(|b| b.is_ascii_whitespace()) {
            return Err(ReadError::BadRequest("Invalid header field name".into()));
        }
        let key = raw_k.to_ascii_lowercase();
        let val = raw_v.trim().to_string();
        if matches!(
            key.as_str(),
            "host" | "origin" | "content-length" | "transfer-encoding"
        ) && headers.contains_key(&key)
        {
            return Err(ReadError::BadRequest(format!("Duplicate '{key}' header")));
        }
        headers.insert(key, val);
    }

    let has_te = headers.contains_key("transfer-encoding");
    let has_cl = headers.contains_key("content-length");
    if has_te && has_cl {
        return Err(ReadError::BadRequest(
            "Both Transfer-Encoding and Content-Length present".into(),
        ));
    }

    if headers
        .get("expect")
        .is_some_and(|v| v.eq_ignore_ascii_case("100-continue"))
    {
        let _ = reader.get_mut().write_all(b"HTTP/1.1 100 Continue\r\n\r\n").await;
        let _ = reader.get_mut().flush().await;
    }

    let body = if let Some(te) = headers.get("transfer-encoding") {
        if !te.trim().eq_ignore_ascii_case("chunked") {
            return Err(ReadError::BadRequest("Unsupported Transfer-Encoding".into()));
        }
        read_chunked_body(reader).await?
    } else if let Some(len_str) = headers.get("content-length") {
        if len_str.is_empty() || !len_str.bytes().all(|b| b.is_ascii_digit()) {
            return Err(ReadError::BadRequest("Invalid Content-Length".into()));
        }
        let len: usize = len_str
            .parse()
            .map_err(|_| ReadError::BadRequest("Invalid Content-Length".into()))?;
        if len > MAX_BODY_BYTES {
            return Err(ReadError::PayloadTooLarge);
        }
        let mut buf = Vec::with_capacity(len.min(64 * 1024));
        if len > 0 {
            let n = reader
                .take(len as u64)
                .read_to_end(&mut buf)
                .await
                .map_err(|_| ReadError::Io)?;
            if n != len {
                return Err(ReadError::Io);
            }
        }
        buf
    } else {
        Vec::new()
    };

    Ok(Some(HttpRequest {
        method: method.to_string(),
        path: path.to_string(),
        version: version.to_string(),
        headers,
        body,
    }))
}

async fn read_chunked_body<R: AsyncBufReadExt + AsyncReadExt + Unpin>(
    reader: &mut R,
) -> Result<Vec<u8>, ReadError> {
    let mut body = Vec::new();
    loop {
        let Some(size_line) = read_line_bounded(reader, MAX_CHUNK_LINE_BYTES).await? else {
            return Err(ReadError::BadRequest("Unexpected EOF in chunk size".into()));
        };
        let size_hex = size_line
            .trim_end_matches(['\r', '\n'])
            .split(';')
            .next()
            .unwrap_or("")
            .trim();
        if size_hex.is_empty() || !size_hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(ReadError::BadRequest("Invalid chunk size".into()));
        }
        let chunk_len = usize::from_str_radix(size_hex, 16)
            .map_err(|_| ReadError::BadRequest("Invalid chunk size".into()))?;
        if chunk_len == 0 {
            let mut trailer_bytes = 0usize;
            loop {
                let remaining = MAX_TRAILER_BYTES.saturating_sub(trailer_bytes);
                if remaining == 0 {
                    return Err(ReadError::BadRequest("Chunk trailers too large".into()));
                }
                let Some(trailer) = read_line_bounded(reader, remaining).await? else {
                    return Err(ReadError::BadRequest("Unexpected EOF in chunk trailers".into()));
                };
                trailer_bytes += trailer.len();
                if trailer.trim_end_matches(['\r', '\n']).is_empty() {
                    break;
                }
            }
            break;
        }
        if body.len().saturating_add(chunk_len) > MAX_BODY_BYTES {
            return Err(ReadError::PayloadTooLarge);
        }
        let n = reader
            .take(chunk_len as u64)
            .read_to_end(&mut body)
            .await
            .map_err(|_| ReadError::Io)?;
        if n != chunk_len {
            return Err(ReadError::Io);
        }

        let mut crlf = [0u8; 2];
        reader
            .read_exact(&mut crlf)
            .await
            .map_err(|_| ReadError::Io)?;
        if &crlf != b"\r\n" {
            return Err(ReadError::BadRequest("Missing CRLF after chunk".into()));
        }
    }
    Ok(body)
}

async fn write_http_response<W: AsyncWriteExt + Unpin>(
    writer: &mut W,
    resp: &HttpResponse,
    close: bool,
) -> std::io::Result<()> {
    let mut head = format!("HTTP/1.1 {} {}\r\n", resp.status_code, resp.reason);
    for (k, v) in &resp.headers {
        head.push_str(&format!("{k}: {v}\r\n"));
    }
    if resp.status_code != 204 && resp.status_code != 304 {
        head.push_str(&format!("Content-Length: {}\r\n", resp.body.len()));
    }
    head.push_str(if close {
        "Connection: close\r\n"
    } else {
        "Connection: keep-alive\r\n"
    });
    head.push_str("\r\n");

    writer.write_all(head.as_bytes()).await?;
    if !resp.body.is_empty() {
        writer.write_all(&resp.body).await?;
    }
    writer.flush().await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mcp::McpRuntimeSnapshot;

    #[test]
    fn host_and_origin_validation_blocks_remote_and_allows_localhost() {
        assert!(is_allowed_localhost_host("127.0.0.1:27080"));
        assert!(is_allowed_localhost_host("localhost:27080"));
        assert!(is_allowed_localhost_host("[::1]:27080"));
        assert!(is_allowed_localhost_host("[::1]"));
        assert!(!is_allowed_localhost_host("evil.com:27080"));
        assert!(!is_allowed_localhost_host("localhost.evil.com"));
        assert!(!is_allowed_localhost_host("localhost:@evil.com"));
        assert!(!is_allowed_localhost_host("localhost:evil.com"));
        assert!(!is_allowed_localhost_host("[localhost]:27080"));
        assert!(!is_allowed_localhost_host("127.0.0.1:99999"));

        assert!(is_allowed_localhost_origin("http://localhost:6274"));
        assert!(is_allowed_localhost_origin("http://127.0.0.1:5173"));
        assert!(is_allowed_localhost_origin("https://[::1]:8443"));
        assert!(!is_allowed_localhost_origin("https://evil.example.com"));
        assert!(!is_allowed_localhost_origin("http://localhost@evil.com"));
        assert!(!is_allowed_localhost_origin("http://localhost:6274/path"));
        assert!(!is_allowed_localhost_origin("http://localhost:6274\rX-Inj: 1"));
    }

    async fn send_duplex_http(state: &Arc<McpSharedState>, raw: &[u8]) -> String {
        let (mut client, server) = tokio::io::duplex(64 * 1024);
        let st = Arc::clone(state);
        let (_tx, rx) = watch::channel(false);
        let task = tokio::spawn(async move {
            handle_stream(server, st, rx).await;
        });
        client.write_all(raw).await.unwrap();
        client.shutdown().await.unwrap();
        let mut out = Vec::new();
        client.read_to_end(&mut out).await.unwrap();
        let _ = task.await;
        String::from_utf8(out).unwrap()
    }

    #[tokio::test]
    async fn streamable_http_initialize_notify_chunked_hot_reload_and_security() {
        let state = Arc::new(McpSharedState::new(
            McpRuntimeSnapshot::default(),
            Arc::new(|_| {}),
        ));

        let init_body = serde_json::json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": { "protocolVersion": "2025-03-26" }
        })
        .to_string();
        let req1 = format!(
            "POST /mcp HTTP/1.1\r\nHost: 127.0.0.1:27080\r\nContent-Type: application/json\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{}",
            init_body.len(),
            init_body
        );
        let res1 = send_duplex_http(&state, req1.as_bytes()).await;
        assert!(res1.starts_with("HTTP/1.1 200 OK\r\n"));
        assert!(res1.contains("\"rumo-mcp\""));

        let notif_body = r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#;
        let req2 = format!(
            "POST /mcp HTTP/1.1\r\nHost: localhost:27080\r\nContent-Type: application/json\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{}",
            notif_body.len(),
            notif_body
        );
        let res2 = send_duplex_http(&state, req2.as_bytes()).await;
        assert!(res2.starts_with("HTTP/1.1 202 Accepted\r\n"));

        let list_body = r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#;
        let req3 = format!(
            "POST /mcp HTTP/1.1\r\nHost: 127.0.0.1:27080\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n{:x}\r\n{}\r\n0\r\n\r\n",
            list_body.len(),
            list_body
        );
        let res3 = send_duplex_http(&state, req3.as_bytes()).await;
        assert!(res3.starts_with("HTTP/1.1 200 OK\r\n"));
        assert!(res3.contains("find_documents"));
        assert!(res3.contains("explain_query"));
        assert!(!res3.contains("insert_documents"));

        use crate::config::{ConnectionProfile, McpConnectionScope, McpDatabaseScope};
        let mut next_snap = (*state.snapshot()).clone();
        next_snap.profiles.push(ConnectionProfile {
            id: "c1".into(),
            name: "Dev".into(),
            ..Default::default()
        });
        next_snap.scopes.push(McpConnectionScope {
            connection_id: "c1".into(),
            enabled: true,
            allow_write: true,
            databases: McpDatabaseScope::All,
        });
        state.update_snapshot(next_snap);
        let res4 = send_duplex_http(&state, req3.as_bytes()).await;
        assert!(res4.contains("insert_documents"));
        assert!(res4.contains("delete_documents"));

        let req5 = "GET /mcp HTTP/1.1\r\nHost: 127.0.0.1:27080\r\nAccept: text/html, */*\r\nConnection: close\r\n\r\n";
        let res5 = send_duplex_http(&state, req5.as_bytes()).await;
        assert!(res5.starts_with("HTTP/1.1 200 OK\r\n"));
        assert!(res5.contains("Rumo MCP is running."));

        let req5_sse = "GET /mcp HTTP/1.1\r\nHost: 127.0.0.1:27080\r\nAccept: text/event-stream\r\nConnection: close\r\n\r\n";
        let res5_sse = send_duplex_http(&state, req5_sse.as_bytes()).await;
        assert!(res5_sse.starts_with("HTTP/1.1 405 Method Not Allowed\r\n"));
        assert!(res5_sse.contains("Rumo MCP is running."));

        let req6 = "POST /mcp HTTP/1.1\r\nHost: 127.0.0.1:27080\r\nOrigin: https://evil.com\r\nConnection: close\r\nContent-Length: 2\r\n\r\n{}";
        let res6 = send_duplex_http(&state, req6.as_bytes()).await;
        assert!(res6.starts_with("HTTP/1.1 403 Forbidden\r\n"));

        let req7 = "OPTIONS /mcp HTTP/1.1\r\nHost: 127.0.0.1:27080\r\nOrigin: http://localhost:6274\r\nConnection: close\r\n\r\n";
        let res7 = send_duplex_http(&state, req7.as_bytes()).await;
        assert!(res7.starts_with("HTTP/1.1 204 No Content\r\n"));
        assert!(res7.contains("Access-Control-Allow-Origin: http://localhost:6274"));
        assert!(!res7.contains("Content-Length:"));

        let req_no_host = "POST /mcp HTTP/1.1\r\nConnection: close\r\nContent-Length: 2\r\n\r\n{}";
        assert!(send_duplex_http(&state, req_no_host.as_bytes())
            .await
            .starts_with("HTTP/1.1 400 Bad Request\r\n"));

        let req_dup_host = "POST /mcp HTTP/1.1\r\nHost: evil.com\r\nHost: 127.0.0.1:27080\r\nConnection: close\r\nContent-Length: 2\r\n\r\n{}";
        assert!(send_duplex_http(&state, req_dup_host.as_bytes())
            .await
            .starts_with("HTTP/1.1 400 Bad Request\r\n"));

        let req_cr_inj = "POST /mcp HTTP/1.1\r\nHost: 127.0.0.1:27080\r\nOrigin: http://localhost:6274\rX-Inj: 1\r\nConnection: close\r\nContent-Length: 2\r\n\r\n{}";
        assert!(send_duplex_http(&state, req_cr_inj.as_bytes())
            .await
            .starts_with("HTTP/1.1 400 Bad Request\r\n"));

        let huge = format!("POST /{} HTTP/1.1\r\nHost: 127.0.0.1:27080\r\n\r\n", "a".repeat(MAX_HEADER_BYTES + 128));
        assert!(send_duplex_http(&state, huge.as_bytes())
            .await
            .starts_with("HTTP/1.1 400 Bad Request\r\n"));
    }

    #[tokio::test]
    async fn shutdown_signal_terminates_active_keep_alive_connection() {
        let state = Arc::new(McpSharedState::new(
            McpRuntimeSnapshot::default(),
            Arc::new(|_| {}),
        ));
        let (mut client, server) = tokio::io::duplex(4096);
        let (tx, rx) = watch::channel(false);
        let task = tokio::spawn(handle_stream(server, state, rx));

        let body = r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#;
        let req = format!(
            "POST /mcp HTTP/1.1\r\nHost: 127.0.0.1:27080\r\nContent-Length: {}\r\n\r\n{}",
            body.len(),
            body
        );
        client.write_all(req.as_bytes()).await.unwrap();
        let mut resp_buf = [0u8; 512];
        let n = client.read(&mut resp_buf).await.unwrap();
        assert!(String::from_utf8_lossy(&resp_buf[..n]).starts_with("HTTP/1.1 200 OK\r\n"));

        tx.send(true).unwrap();
        tokio::time::timeout(Duration::from_secs(1), task)
            .await
            .expect("keep-alive handler must exit promptly on shutdown")
            .unwrap();
    }

    #[tokio::test]
    async fn tcp_loopback_streamable_http_round_trip() {
        let listener = match TcpListener::bind("127.0.0.1:0").await {
            Ok(l) => l,
            Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => return,
            Err(e) => panic!("failed to bind 127.0.0.1:0: {e}"),
        };
        let state = Arc::new(McpSharedState::new(
            McpRuntimeSnapshot::default(),
            Arc::new(|_| {}),
        ));
        let port = listener.local_addr().unwrap().port();
        let (tx, rx) = watch::channel(false);
        let task = tokio::spawn(serve(listener, Arc::clone(&state), rx));

        let body = r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#;
        let raw = format!(
            "POST /mcp HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nContent-Type: application/json\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{}",
            body.len(),
            body
        );
        let mut stream = match TcpStream::connect(format!("127.0.0.1:{port}")).await {
            Ok(s) => s,
            Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => {
                let _ = tx.send(true);
                let _ = task.await;
                return;
            }
            Err(e) => panic!("failed to connect 127.0.0.1:{port}: {e}"),
        };
        stream.write_all(raw.as_bytes()).await.unwrap();
        stream.flush().await.unwrap();
        let mut out = Vec::new();
        stream.read_to_end(&mut out).await.unwrap();
        let resp = String::from_utf8(out).unwrap();
        assert!(resp.starts_with("HTTP/1.1 200 OK\r\n"));
        assert!(resp.contains("\"result\":{}"));

        let _ = tx.send(true);
        let _ = task.await;
    }
}
