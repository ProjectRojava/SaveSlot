//! HTTP `CONNECT` tunnel (RFC 9110 §9.3.6) with optional Basic proxy authentication.

use base64::Engine as _;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

use crate::{NetError, ProxyConfig, io_err};

const KIND: &str = "HTTP proxy";
/// A response head larger than this is not a proxy answering.
const MAX_HEAD: usize = 16 * 1024;

pub(crate) async fn handshake(
    s: &mut TcpStream,
    proxy: &ProxyConfig,
    host: &str,
    port: u16,
) -> Result<(), NetError> {
    let authority = if host.contains(':') {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    };
    let mut req = format!(
        "CONNECT {authority} HTTP/1.1\r\nHost: {authority}\r\nProxy-Connection: keep-alive\r\n"
    );
    if let Some(user) = &proxy.user {
        let cred = format!("{user}:{}", proxy.password.as_deref().unwrap_or_default());
        let b64 = base64::engine::general_purpose::STANDARD.encode(cred);
        req.push_str(&format!("Proxy-Authorization: Basic {b64}\r\n"));
    }
    req.push_str("\r\n");
    s.write_all(req.as_bytes())
        .await
        .map_err(|e| io_err(KIND, e))?;

    // Read the head one byte at a time: whatever follows it belongs to the tunnel (the server's
    // first bytes) and must stay in the socket.
    let mut head = Vec::with_capacity(256);
    let mut b = [0u8; 1];
    while !head.ends_with(b"\r\n\r\n") {
        if head.len() >= MAX_HEAD {
            return Err(NetError::Protocol {
                kind: KIND,
                detail: "the response head is too long".into(),
            });
        }
        s.read_exact(&mut b).await.map_err(|e| io_err(KIND, e))?;
        head.push(b[0]);
    }
    let text = String::from_utf8_lossy(&head);
    let status_line = text.lines().next().unwrap_or_default();
    let mut parts = status_line.split_whitespace();
    let (version, code) = (
        parts.next().unwrap_or_default(),
        parts.next().unwrap_or_default(),
    );
    if !version.starts_with("HTTP/") {
        return Err(NetError::Protocol {
            kind: KIND,
            detail: "the reply is not an HTTP response".into(),
        });
    }
    match code {
        "200" => Ok(()),
        "407" => Err(NetError::ProxyAuthFailed),
        _ => Err(NetError::ProxyRefused(status_line.trim().to_owned())),
    }
}
