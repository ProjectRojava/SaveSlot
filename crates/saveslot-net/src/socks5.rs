//! SOCKS5 client handshake (RFC 1928) with optional username/password (RFC 1929).

use std::net::IpAddr;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

use crate::{NetError, ProxyConfig, io_err};

const KIND: &str = "SOCKS5 proxy";

fn proto(detail: &str) -> NetError {
    NetError::Protocol {
        kind: KIND,
        detail: detail.into(),
    }
}

fn reply_text(code: u8) -> &'static str {
    match code {
        1 => "general failure",
        2 => "connection not allowed by the proxy's rules",
        3 => "network unreachable",
        4 => "host unreachable",
        5 => "connection refused by the target",
        6 => "TTL expired",
        7 => "command not supported",
        8 => "address type not supported",
        _ => "unknown error",
    }
}

pub(crate) async fn handshake(
    s: &mut TcpStream,
    proxy: &ProxyConfig,
    host: &str,
    port: u16,
) -> Result<(), NetError> {
    let auth = proxy.user.is_some();
    // Greeting: version 5, the methods we accept (no auth, and user/password when we have one).
    let greeting: &[u8] = if auth {
        &[5, 2, 0x00, 0x02]
    } else {
        &[5, 1, 0x00]
    };
    s.write_all(greeting).await.map_err(|e| io_err(KIND, e))?;
    let mut choice = [0u8; 2];
    s.read_exact(&mut choice)
        .await
        .map_err(|e| io_err(KIND, e))?;
    if choice[0] != 5 {
        return Err(proto("the reply does not start with version 5"));
    }
    match choice[1] {
        0x00 => {}
        0x02 if auth => authenticate(s, proxy).await?,
        0xFF => {
            return Err(if auth {
                NetError::ProxyAuthFailed
            } else {
                NetError::ProxyRefused(
                    "it requires authentication, but no proxy user is configured".into(),
                )
            });
        }
        _ => return Err(proto("it chose an authentication method we did not offer")),
    }

    // CONNECT request. A literal IP goes as an address, anything else as a name for the proxy to resolve.
    let mut req = vec![5, 1, 0];
    match host.parse::<IpAddr>() {
        Ok(IpAddr::V4(a)) => {
            req.push(1);
            req.extend_from_slice(&a.octets());
        }
        Ok(IpAddr::V6(a)) => {
            req.push(4);
            req.extend_from_slice(&a.octets());
        }
        Err(_) => {
            let name = host.as_bytes();
            let len = u8::try_from(name.len())
                .map_err(|_| proto("the host name is longer than 255 bytes"))?;
            req.push(3);
            req.push(len);
            req.extend_from_slice(name);
        }
    }
    req.extend_from_slice(&port.to_be_bytes());
    s.write_all(&req).await.map_err(|e| io_err(KIND, e))?;

    let mut head = [0u8; 4];
    s.read_exact(&mut head).await.map_err(|e| io_err(KIND, e))?;
    if head[0] != 5 {
        return Err(proto("the reply does not start with version 5"));
    }
    if head[1] != 0 {
        return Err(NetError::ProxyRefused(reply_text(head[1]).into()));
    }
    // Skip the bound address: its length depends on the type.
    let skip = match head[3] {
        1 => 4,
        4 => 16,
        3 => {
            let mut l = [0u8; 1];
            s.read_exact(&mut l).await.map_err(|e| io_err(KIND, e))?;
            l[0] as usize
        }
        _ => return Err(proto("the reply has an unknown address type")),
    };
    let mut rest = vec![0u8; skip + 2];
    s.read_exact(&mut rest).await.map_err(|e| io_err(KIND, e))?;
    Ok(())
}

async fn authenticate(s: &mut TcpStream, proxy: &ProxyConfig) -> Result<(), NetError> {
    let user = proxy.user.as_deref().unwrap_or_default().as_bytes();
    let pass = proxy.password.as_deref().unwrap_or_default().as_bytes();
    let (Ok(ul), Ok(pl)) = (u8::try_from(user.len()), u8::try_from(pass.len())) else {
        return Err(NetError::ProxyRefused(
            "the proxy user name and password must each be at most 255 bytes".into(),
        ));
    };
    let mut msg = vec![1, ul];
    msg.extend_from_slice(user);
    msg.push(pl);
    msg.extend_from_slice(pass);
    s.write_all(&msg).await.map_err(|e| io_err(KIND, e))?;
    let mut reply = [0u8; 2];
    s.read_exact(&mut reply)
        .await
        .map_err(|e| io_err(KIND, e))?;
    if reply[1] == 0 {
        Ok(())
    } else {
        Err(NetError::ProxyAuthFailed)
    }
}
