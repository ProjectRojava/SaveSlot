//! A minimal simple-query-protocol client, only to drive `COPY FROM STDIN` on CockroachDB, which
//! refuses COPY through the extended protocol that `tokio-postgres::Client::copy_in` uses.

use bytes::{Bytes, BytesMut};
use fallible_iterator::FallibleIterator;
use postgres_protocol::message::{backend, frontend};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

pub struct Raw {
    s: TcpStream,
    rbuf: BytesMut,
    pub key: (i32, i32),
    addr: String,
}

fn err_text(body: &backend::ErrorResponseBody) -> String {
    let mut code = String::new();
    let mut msg = String::new();
    let mut f = body.fields();
    while let Ok(Some(field)) = f.next() {
        let v = String::from_utf8_lossy(field.value_bytes()).into_owned();
        match field.type_() {
            b'C' => code = v,
            b'M' => msg = v,
            _ => {}
        }
    }
    format!("{code} {msg}").chars().take(160).collect()
}

impl Raw {
    pub async fn connect(addr: &str, user: &str, db: &str) -> Raw {
        let mut s = TcpStream::connect(addr).await.expect("tcp");
        s.set_nodelay(true).unwrap();
        let mut b = BytesMut::new();
        frontend::startup_message([("user", user), ("database", db)].into_iter(), &mut b).unwrap();
        s.write_all(&b).await.unwrap();
        let mut r = Raw {
            s,
            rbuf: BytesMut::new(),
            key: (0, 0),
            addr: addr.to_owned(),
        };
        loop {
            match r.next().await {
                backend::Message::BackendKeyData(k) => r.key = (k.process_id(), k.secret_key()),
                backend::Message::ReadyForQuery(_) => break,
                backend::Message::ErrorResponse(e) => panic!("startup: {}", err_text(&e)),
                _ => {}
            }
        }
        r
    }

    async fn next(&mut self) -> backend::Message {
        loop {
            if let Some(m) = backend::Message::parse(&mut self.rbuf).expect("parse") {
                return m;
            }
            let n = self.s.read_buf(&mut self.rbuf).await.expect("read");
            assert!(n > 0, "server closed the connection");
        }
    }

    pub async fn simple(&mut self, sql: &str) -> Result<(), String> {
        let mut b = BytesMut::new();
        frontend::query(sql, &mut b).unwrap();
        self.s.write_all(&b).await.unwrap();
        let mut res = Ok(());
        loop {
            match self.next().await {
                backend::Message::ErrorResponse(e) => res = Err(err_text(&e)),
                backend::Message::ReadyForQuery(_) => return res,
                _ => {}
            }
        }
    }

    /// `COPY … FROM STDIN` with the chunks as CopyData; returns rows copied. The server may answer
    /// with an error before CopyDone: we keep sending (as libpq does) and read the result at the end.
    pub async fn copy(
        &mut self,
        sql: &str,
        chunks: impl IntoIterator<Item = Bytes>,
    ) -> Result<u64, String> {
        let mut b = BytesMut::new();
        frontend::query(sql, &mut b).unwrap();
        self.s.write_all(&b).await.unwrap();
        match self.next().await {
            backend::Message::CopyInResponse(_) => {}
            backend::Message::ErrorResponse(e) => {
                let t = err_text(&e);
                while !matches!(self.next().await, backend::Message::ReadyForQuery(_)) {}
                return Err(t);
            }
            _ => return Err("unexpected message".into()),
        }
        for c in chunks {
            let mut b = BytesMut::new();
            frontend::CopyData::new(c).unwrap().write(&mut b);
            if self.s.write_all(&b).await.is_err() {
                break;
            }
        }
        let mut b = BytesMut::new();
        frontend::copy_done(&mut b);
        let _ = self.s.write_all(&b).await;
        let mut res = Err("no CommandComplete".to_owned());
        loop {
            match self.next().await {
                backend::Message::CommandComplete(c) => {
                    let tag = c.tag().unwrap_or("").to_owned();
                    res = Ok(tag
                        .rsplit(' ')
                        .next()
                        .and_then(|n| n.parse().ok())
                        .unwrap_or(0));
                }
                backend::Message::ErrorResponse(e) => res = Err(err_text(&e)),
                backend::Message::ReadyForQuery(_) => return res,
                _ => {}
            }
        }
    }

    pub fn canceller(&self) -> (String, (i32, i32)) {
        (self.addr.clone(), self.key)
    }
}

pub async fn cancel(addr: &str, key: (i32, i32)) -> bool {
    let Ok(mut s) = TcpStream::connect(addr).await else {
        return false;
    };
    let mut b = BytesMut::new();
    frontend::cancel_request(key.0, key.1, &mut b);
    s.write_all(&b).await.is_ok()
}
