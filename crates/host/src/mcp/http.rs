use super::*;
use bytes::Bytes;
use http_body_util::{BodyExt, Full, Limited};
use hyper::{Response, server::conn::http1, service::service_fn};
use hyper_util::rt::{TokioIo, TokioTimer};

pub(super) type HttpResponse = Response<Full<Bytes>>;
pub(super) fn response(status: u16, session: Option<String>, body: Vec<u8>) -> HttpResponse {
    let mut builder = Response::builder().status(status);
    if let Some(id) = session {
        builder = builder.header("mcp-session-id", id)
    }
    if !body.is_empty() {
        builder = builder.header("content-type", "application/json")
    }
    builder
        .body(Full::new(Bytes::from(body)))
        .expect("valid MCP response")
}
pub(super) fn jsonrpc_http_response(
    status: u16,
    session: Option<String>,
    payload: Value,
) -> HttpResponse {
    response(
        status,
        session,
        serde_json::to_vec(&payload).expect("JSON value"),
    )
}
fn method_not_allowed() -> HttpResponse {
    let mut res = response(405, None, Vec::new());
    res.headers_mut().insert(
        "allow",
        hyper::header::HeaderValue::from_static("POST, DELETE"),
    );
    res
}
pub(super) async fn serve_connection(
    server: Arc<McpServer>,
    stream: TcpStream,
    shutdown: Arc<Notify>,
) {
    let _ = stream.set_nodelay(true);
    let service = service_fn(move |req| {
        let server = Arc::clone(&server);
        async move { Ok::<_, std::convert::Infallible>(route_http_request(&server, req).await) }
    });
    let mut builder = http1::Builder::new();
    builder
        .half_close(true)
        .timer(TokioTimer::new())
        .header_read_timeout(KEEP_ALIVE_IDLE_TIMEOUT)
        .max_headers(MAX_HTTP_HEADERS)
        .max_buf_size(MAX_HTTP_HEADER_LINE_BYTES);
    let connection = builder.serve_connection(TokioIo::new(stream), service);
    tokio::select! { _=shutdown.notified()=>{}, _=connection=>{} }
}
async fn route_http_request(
    server: &Arc<McpServer>,
    req: hyper::Request<hyper::body::Incoming>,
) -> HttpResponse {
    let token = match extract_and_verify_request_token(req.uri().path(), req.headers()) {
        Ok(token) => token,
        Err(msg) => {
            return jsonrpc_http_response(
                401,
                None,
                json!({
                    "jsonrpc": "2.0",
                    "id": Value::Null,
                    "error": {
                        "code": -32001,
                        "message": msg,
                    }
                }),
            );
        }
    };

    match req.method().as_str() {
        "POST" => {
            let body = Limited::new(req.into_body(), MAX_HTTP_BODY_BYTES);
            match tokio::time::timeout(KEEP_ALIVE_IDLE_TIMEOUT, body.collect()).await {
                Ok(Ok(data)) => {
                    // Finish an accepted mutation and record its result even if the peer closes.
                    let server = Arc::clone(server);
                    tokio::spawn(
                        async move { server.handle_jsonrpc(&token, &data.to_bytes()).await },
                    )
                    .await
                    .unwrap_or_else(|_| response(500, None, Vec::new()))
                }
                Ok(Err(_)) => response(413, None, Vec::new()),
                Err(_) => response(408, None, Vec::new()),
            }
        }
        "DELETE" => response(204, None, Vec::new()),
        "GET" => {
            // Confirm caller is authorized before signaling that standalone SSE GET is unused.
            match server.begin_authorized_call(&token) {
                Ok(_guard) => method_not_allowed(),
                Err(AuthFailure::Unauthorized(msg)) => jsonrpc_http_response(
                    401,
                    None,
                    json!({
                        "jsonrpc": "2.0",
                        "id": Value::Null,
                        "error": { "code": -32001, "message": msg }
                    }),
                ),
                Err(AuthFailure::Fenced(msg)) => jsonrpc_http_response(
                    403,
                    None,
                    json!({
                        "jsonrpc": "2.0",
                        "id": Value::Null,
                        "error": { "code": -32001, "message": msg }
                    }),
                ),
            }
        }
        _ => method_not_allowed(),
    }
}

fn extract_and_verify_request_token(
    raw_path: &str,
    headers: &hyper::HeaderMap,
) -> Result<String, String> {
    let path = raw_path;
    for name in ["authorization", "x-devcroft-mcp-token"] {
        if headers.get_all(name).iter().count() > 1 {
            return Err("duplicate authentication header".into());
        }
    }
    let path_token: Option<&str> = if path == "/mcp" || path == "/mcp/" {
        None
    } else if let Some(rest) = path.strip_prefix("/mcp/") {
        let trimmed = rest.trim_end_matches('/');
        if trimmed.is_empty() || trimmed.contains('/') {
            return Err("invalid MCP endpoint path".to_owned());
        }
        Some(trimmed)
    } else {
        return Err(format!("unknown MCP endpoint path '{path}'"));
    };

    let bearer_token: Option<&str> = headers.get("authorization").and_then(|val| {
        let mut parts = val.to_str().ok()?.splitn(2, ' ');
        let scheme = parts.next()?;
        let tok = parts.next()?.trim();
        if scheme.eq_ignore_ascii_case("bearer") && !tok.is_empty() {
            Some(tok)
        } else {
            None
        }
    });

    let custom_header_token: Option<&str> = headers
        .get("x-devcroft-mcp-token")
        .and_then(|s| s.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty());

    let candidates: Vec<&str> = [path_token, bearer_token, custom_header_token]
        .into_iter()
        .flatten()
        .collect();
    let Some(&first) = candidates.first() else {
        return Err("missing MCP authentication token".to_owned());
    };
    if candidates.iter().any(|&c| c != first) {
        return Err("conflicting MCP authentication tokens between URL and headers".to_owned());
    }
    Ok(first.to_owned())
}
