//! In-process SOCKS5 and HTTP CONNECT proxies for tests. They really forward bytes, record what the
//! client asked for, and can be told to refuse, to demand credentials or to stay silent.

use std::net::SocketAddr;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Behavior {
    /// Forward to the target.
    Allow,
    /// Refuse the target (SOCKS5 reply code 2 / HTTP 403).
    Refuse,
    /// Accept the connection and never answer.
    Silent,
}

pub struct TestProxy {
    pub addr: SocketAddr,
    /// `host:port` of every tunnel requested, in order.
    pub targets: Arc<Mutex<Vec<String>>>,
    /// Connections accepted.
    pub accepted: Arc<AtomicUsize>,
    task: tokio::task::JoinHandle<()>,
}

impl TestProxy {
    pub fn port(&self) -> u16 {
        self.addr.port()
    }

    pub fn requested(&self) -> Vec<String> {
        self.targets
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }
}

impl Drop for TestProxy {
    fn drop(&mut self) {
        self.task.abort();
    }
}

type Creds = Option<(String, String)>;

async fn serve(socks: bool, creds: Creds, behavior: Behavior) -> TestProxy {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind a test proxy");
    let addr = listener.local_addr().expect("local address");
    let targets = Arc::new(Mutex::new(Vec::new()));
    let accepted = Arc::new(AtomicUsize::new(0));
    let (t2, a2) = (targets.clone(), accepted.clone());
    let task = tokio::spawn(async move {
        loop {
            let Ok((client, _)) = listener.accept().await else {
                break;
            };
            a2.fetch_add(1, Ordering::SeqCst);
            let (creds, targets) = (creds.clone(), t2.clone());
            tokio::spawn(async move {
                if behavior == Behavior::Silent {
                    tokio::time::sleep(std::time::Duration::from_secs(3600)).await;
                    return;
                }
                let _ = if socks {
                    socks_session(client, creds, behavior, targets).await
                } else {
                    http_session(client, creds, behavior, targets).await
                };
            });
        }
    });
    TestProxy {
        addr,
        targets,
        accepted,
        task,
    }
}

/// A SOCKS5 proxy. With `creds` it demands username/password.
pub async fn socks5_server(creds: Option<(&str, &str)>, behavior: Behavior) -> TestProxy {
    serve(
        true,
        creds.map(|(u, p)| (u.to_owned(), p.to_owned())),
        behavior,
    )
    .await
}

/// An HTTP CONNECT proxy. With `creds` it demands Basic authentication.
pub async fn http_connect_server(creds: Option<(&str, &str)>, behavior: Behavior) -> TestProxy {
    serve(
        false,
        creds.map(|(u, p)| (u.to_owned(), p.to_owned())),
        behavior,
    )
    .await
}

async fn socks_session(
    mut c: TcpStream,
    creds: Creds,
    behavior: Behavior,
    targets: Arc<Mutex<Vec<String>>>,
) -> std::io::Result<()> {
    let mut g = [0u8; 2];
    c.read_exact(&mut g).await?;
    let mut methods = vec![0u8; g[1] as usize];
    c.read_exact(&mut methods).await?;
    if creds.is_some() {
        if !methods.contains(&2) {
            return c.write_all(&[5, 0xFF]).await;
        }
        c.write_all(&[5, 2]).await?;
        let mut v = [0u8; 2];
        c.read_exact(&mut v).await?;
        let mut user = vec![0u8; v[1] as usize];
        c.read_exact(&mut user).await?;
        let mut pl = [0u8; 1];
        c.read_exact(&mut pl).await?;
        let mut pass = vec![0u8; pl[0] as usize];
        c.read_exact(&mut pass).await?;
        let ok = creds
            .as_ref()
            .is_some_and(|(u, p)| u.as_bytes() == user && p.as_bytes() == pass);
        c.write_all(&[1, u8::from(!ok)]).await?;
        if !ok {
            return Ok(());
        }
    } else {
        c.write_all(&[5, 0]).await?;
    }
    let mut h = [0u8; 4];
    c.read_exact(&mut h).await?;
    let host = match h[3] {
        1 => {
            let mut a = [0u8; 4];
            c.read_exact(&mut a).await?;
            std::net::Ipv4Addr::from(a).to_string()
        }
        4 => {
            let mut a = [0u8; 16];
            c.read_exact(&mut a).await?;
            std::net::Ipv6Addr::from(a).to_string()
        }
        _ => {
            let mut l = [0u8; 1];
            c.read_exact(&mut l).await?;
            let mut n = vec![0u8; l[0] as usize];
            c.read_exact(&mut n).await?;
            String::from_utf8_lossy(&n).into_owned()
        }
    };
    let mut p = [0u8; 2];
    c.read_exact(&mut p).await?;
    let target = format!("{host}:{}", u16::from_be_bytes(p));
    targets
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .push(target.clone());
    if behavior == Behavior::Refuse {
        return c.write_all(&[5, 2, 0, 1, 0, 0, 0, 0, 0, 0]).await;
    }
    let Ok(mut up) = TcpStream::connect(&target).await else {
        return c.write_all(&[5, 5, 0, 1, 0, 0, 0, 0, 0, 0]).await;
    };
    c.write_all(&[5, 0, 0, 1, 127, 0, 0, 1, 0, 0]).await?;
    tokio::io::copy_bidirectional(&mut c, &mut up)
        .await
        .map(|_| ())
}

async fn http_session(
    mut c: TcpStream,
    creds: Creds,
    behavior: Behavior,
    targets: Arc<Mutex<Vec<String>>>,
) -> std::io::Result<()> {
    let mut head = Vec::new();
    let mut b = [0u8; 1];
    while !head.ends_with(b"\r\n\r\n") {
        c.read_exact(&mut b).await?;
        head.push(b[0]);
    }
    let text = String::from_utf8_lossy(&head).into_owned();
    let first = text.lines().next().unwrap_or_default().to_owned();
    let target = first
        .split_whitespace()
        .nth(1)
        .unwrap_or_default()
        .to_owned();
    if let Some((u, p)) = &creds {
        use base64::Engine as _;
        let want = format!(
            "Proxy-Authorization: Basic {}",
            base64::engine::general_purpose::STANDARD.encode(format!("{u}:{p}"))
        );
        if !text.lines().any(|l| l == want) {
            return c
                .write_all(b"HTTP/1.1 407 Proxy Authentication Required\r\nProxy-Authenticate: Basic\r\n\r\n")
                .await;
        }
    }
    targets
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .push(target.clone());
    if behavior == Behavior::Refuse {
        return c.write_all(b"HTTP/1.1 403 Forbidden\r\n\r\n").await;
    }
    let Ok(mut up) = TcpStream::connect(&target).await else {
        return c.write_all(b"HTTP/1.1 502 Bad Gateway\r\n\r\n").await;
    };
    c.write_all(b"HTTP/1.1 200 Connection established\r\n\r\n")
        .await?;
    tokio::io::copy_bidirectional(&mut c, &mut up)
        .await
        .map(|_| ())
}
