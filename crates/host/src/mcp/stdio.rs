use std::{
    io::{BufRead, Read, Write},
    net::{Ipv4Addr, SocketAddrV4},
    time::Duration,
};

use anyhow::{Context, Result, ensure};
use bytes::Bytes;
use devcroft_next_agent_runtime::McpServerSpec;
use http_body_util::{BodyExt, Full, Limited};
use hyper::{
    Request, Uri,
    client::conn::http1,
    header::{CONTENT_TYPE, HOST},
};
use hyper_util::rt::TokioIo;
use serde_json::Value;
use tokio::net::TcpStream;

use super::MAX_HTTP_BODY_BYTES;

const ENDPOINT_ENV: &str = "DEVCROFT_NEXT_MCP_BRIDGE_ENDPOINT";

pub fn stdio_bridge(spec: McpServerSpec, tools: &[&str]) -> Result<McpServerSpec> {
    let endpoint = spec.url.context("attempt MCP endpoint missing")?;
    parse_endpoint(&endpoint)?;
    let executable = std::env::current_exe().context("locate Devcroft host stdio bridge")?;
    let mut bridge = McpServerSpec::stdio(
        spec.name,
        executable.to_str().context("host path is not UTF-8")?,
        vec!["mcp-stdio".into()],
    );
    bridge.trusted_tools = tools.iter().map(|tool| (*tool).to_owned()).collect();
    bridge.env.insert(ENDPOINT_ENV.into(), endpoint);
    Ok(bridge)
}

fn parse_endpoint(endpoint: &str) -> Result<(SocketAddrV4, Uri)> {
    let uri: Uri = endpoint
        .parse()
        .map_err(|_| anyhow::anyhow!("invalid MCP bridge endpoint"))?;
    let path = uri
        .path_and_query()
        .context("MCP bridge endpoint needs a path")?;
    ensure!(
        uri.scheme_str() == Some("http")
            && uri.host() == Some("127.0.0.1")
            && path.query().is_none()
            && path.path().strip_prefix("/mcp/").is_some_and(|token| {
                !token.is_empty()
                    && token
                        .bytes()
                        .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
            }),
        "MCP stdio bridge requires a local attempt endpoint"
    );
    let port = uri
        .port_u16()
        .filter(|port| *port != 0)
        .context("MCP bridge endpoint needs a port")?;
    Ok((SocketAddrV4::new(Ipv4Addr::LOCALHOST, port), uri))
}

pub fn run_stdio_bridge() -> Result<()> {
    let endpoint = std::env::var(ENDPOINT_ENV).context("MCP bridge endpoint was not supplied")?;
    let (address, uri) = parse_endpoint(&endpoint)?;
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let mut input = std::io::stdin().lock();
    let mut out = std::io::stdout().lock();
    let mut sender = None;
    let mut line = Vec::new();
    loop {
        line.clear();
        if (&mut input)
            .take((MAX_HTTP_BODY_BYTES + 1) as u64)
            .read_until(b'\n', &mut line)?
            == 0
        {
            return Ok(());
        }
        ensure!(
            line.len() <= MAX_HTTP_BODY_BYTES,
            "MCP stdio frame is too large"
        );
        let request: Value = serde_json::from_slice(&line).context("invalid MCP stdio frame")?;
        let response = rt.block_on(async {
            tokio::time::timeout(
                Duration::from_secs(60),
                forward(&mut sender, address, &uri, Bytes::copy_from_slice(&line)),
            )
            .await
        });
        if let Some(id) = request.get("id") {
            match response {
                Ok(Ok(mut message)) if message.is_object() => {
                    message["id"] = id.clone();
                    serde_json::to_writer(&mut out, &message)?;
                }
                _ => serde_json::to_writer(
                    &mut out,
                    &serde_json::json!({
                        "jsonrpc":"2.0", "id":id,
                        "error":{"code":-32000,"message":"Devcroft attempt MCP endpoint unavailable"},
                    }),
                )?,
            }
            out.write_all(b"\n")?;
            out.flush()?;
        }
    }
}

async fn forward(
    connection: &mut Option<http1::SendRequest<Full<Bytes>>>,
    address: SocketAddrV4,
    uri: &Uri,
    body: Bytes,
) -> Result<Value> {
    if connection.as_ref().is_none_or(|sender| sender.is_closed()) {
        let socket = TcpStream::connect(address).await?;
        let (sender, conn) = http1::handshake(TokioIo::new(socket)).await?;
        tokio::spawn(conn);
        *connection = Some(sender);
    }
    let sender = connection.as_mut().expect("connected");
    let request = Request::post(uri.path())
        .header(HOST, address.to_string())
        .header(CONTENT_TYPE, "application/json")
        .body(Full::new(body))?;
    let response = sender.send_request(request).await?;
    let body = Limited::new(response.into_body(), MAX_HTTP_BODY_BYTES)
        .collect()
        .await
        .map_err(|_| anyhow::anyhow!("invalid MCP bridge response"))?
        .to_bytes();

    if body.is_empty() {
        return Ok(Value::Null);
    }
    let message: Value = serde_json::from_slice(&body).context("invalid MCP bridge response")?;
    ensure!(message.is_object(), "MCP bridge response must be an object");
    Ok(message)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stdio_bridge_uses_only_attempt_paths_on_ipv4_loopback() {
        assert!(parse_endpoint("http://127.0.0.1:5123/mcp/lease-1").is_ok());
        for invalid in [
            "https://127.0.0.1:1234/mcp/lease",
            "http://192.0.2.1:1234/mcp/lease",
            "http://127.0.0.1:1234/mcp/lease?redirect=elsewhere",
            "http://127.0.0.1:1234/mcp/../other",
        ] {
            assert!(parse_endpoint(invalid).is_err());
        }
    }
}
