//! The live feed (cloud-sync.md §3, §6.3): one WebSocket per synced library,
//! `GET /v1/libraries/:id/live`, on which the service says when another
//! device moved the head. Blocking, read with a short timeout so the thread
//! holding it can check whether to stop; the runtime reconnects and polls.

use super::super::{Error, Result};
use super::api::{self, Live};
use std::io::{Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::sync::Mutex;
use std::time::Duration;
use tungstenite::stream::MaybeTlsStream;
use tungstenite::{Message, WebSocket, client::IntoClientRequest};

pub struct Feed { ws: WebSocket<MaybeTlsStream<TcpStream>> }

/// How long one [`Feed::next`] waits for a message.
pub const TICK: Duration = Duration::from_secs(5);

fn offline(e: impl std::fmt::Display) -> Error { Error::Offline(e.to_string()) }

/// Connects to the feed of `library`; `app` is the `PawMD-App` header.
pub fn connect(base: &str, token: &str, app: &str, library: &str) -> Result<Feed> {
    let (scheme, rest) = base.split_once("://").ok_or_else(|| Error::Other(format!("bad service address {base}")))?;
    let tls = scheme == "https";
    let hostport = rest.split('/').next().unwrap_or(rest);
    let addr = if hostport.contains(':') { hostport.to_string() } else { format!("{hostport}:{}", if tls { 443 } else { 80 }) };
    let url = format!("{}://{rest}/v1/libraries/{library}/live", if tls { "wss" } else { "ws" });
    let mut req = url.as_str().into_client_request().map_err(|e| Error::Other(e.to_string()))?;
    let h = req.headers_mut();
    let val = |s: &str| s.parse().map_err(|_| Error::Other("bad header".into()));
    h.insert("Authorization", val(&format!("Bearer {token}"))?);
    h.insert(api::H_PROTOCOL, val(&api::PROTOCOL.to_string())?);
    h.insert(api::H_APP, val(app)?);
    let stream = match proxy() { Some(p) if !hostport.starts_with("localhost") && !hostport.starts_with("127.") => tunnel(&p, &addr)?, _ => dial(&addr)? };
    let _ = stream.set_read_timeout(Some(Duration::from_secs(20)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(20)));
    let (ws, _) = tungstenite::client_tls_with_config(req, stream, None, None).map_err(|e| match e {
        tungstenite::HandshakeError::Failure(tungstenite::Error::Http(r)) => match r.status().as_u16() {
            401 | 403 => Error::Auth("sign in again".into()),
            404 | 410 => Error::NotFound("no such library".into()),
            426 => Error::Upgrade,
            s => Error::Offline(format!("live feed: HTTP {s}")),
        },
        e => offline(e),
    })?;
    let sock = match ws.get_ref() { MaybeTlsStream::Plain(s) => s, MaybeTlsStream::Rustls(s) => s.get_ref(), _ => return Ok(Feed { ws }) };
    let _ = sock.set_read_timeout(Some(TICK));
    Ok(Feed { ws })
}

static SYSTEM_PROXY: Mutex<Option<String>> = Mutex::new(None);

/// The system's proxy (`http://host:port`), which the app finds off the main
/// thread; `HTTPS_PROXY` and the like come before it, as for the rest of sync.
pub fn set_system_proxy(proxy: Option<String>) { *SYSTEM_PROXY.lock().unwrap_or_else(|e| e.into_inner()) = proxy }

fn proxy() -> Option<String> {
    ["https_proxy", "HTTPS_PROXY", "all_proxy", "ALL_PROXY"].iter().find_map(|k| std::env::var(k).ok().filter(|v| !v.is_empty()))
        .or_else(|| SYSTEM_PROXY.lock().unwrap_or_else(|e| e.into_inner()).clone())
}

fn dial(addr: &str) -> Result<TcpStream> {
    let to = addr.to_socket_addrs().map_err(offline)?.next().ok_or_else(|| Error::Offline(format!("{addr}: no address")))?;
    TcpStream::connect_timeout(&to, Duration::from_secs(15)).map_err(offline)
}

/// A connection to `addr` through an HTTP proxy (`CONNECT`); other kinds of
/// proxy aren't spoken here, so those connect directly.
fn tunnel(proxy: &str, addr: &str) -> Result<TcpStream> {
    let Some(rest) = proxy.strip_prefix("http://") else { return dial(addr) };
    let rest = rest.split('/').next().unwrap_or(rest);
    let (auth, host) = match rest.rsplit_once('@') { Some((a, h)) => (Some(a), h), None => (None, rest) };
    let host = if host.contains(':') { host.to_string() } else { format!("{host}:80") };
    let mut s = dial(&host)?;
    let _ = s.set_read_timeout(Some(Duration::from_secs(20)));
    let mut req = format!("CONNECT {addr} HTTP/1.1\r\nHost: {addr}\r\n");
    if let Some(a) = auth {
        use base64::Engine;
        req += &format!("Proxy-Authorization: Basic {}\r\n", base64::engine::general_purpose::STANDARD.encode(a));
    }
    req += "\r\n";
    s.write_all(req.as_bytes()).map_err(offline)?;
    // The reply's head, byte by byte, so nothing of what follows is read.
    let mut head = vec![];
    let mut b = [0u8];
    while !head.ends_with(b"\r\n\r\n") {
        if head.len() > 8192 || s.read(&mut b).map_err(offline)? == 0 { return Err(Error::Offline("proxy closed the connection".into())) }
        head.push(b[0]);
    }
    let status = String::from_utf8_lossy(&head);
    let status = status.lines().next().unwrap_or("");
    if status.split_whitespace().nth(1) != Some("200") { return Err(Error::Offline(format!("proxy: {status}"))) }
    Ok(s)
}

impl Feed {
    /// The next message, or None when none came within [`TICK`]. Err when the connection is gone.
    pub fn read(&mut self) -> Result<Option<Live>> {
        match self.ws.read() {
            Ok(Message::Text(t)) => Ok(serde_json::from_str(t.as_str()).ok()),
            Ok(Message::Close(_)) => Err(Error::Offline("the live feed closed".into())),
            Ok(_) => Ok(None),
            Err(tungstenite::Error::Io(e)) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => Ok(None),
            Err(e) => Err(offline(e)),
        }
    }

    /// Keeps the connection (and any proxy on the way) awake: a WebSocket ping, answered by the edge.
    pub fn ping(&mut self) -> Result<()> { self.ws.send(Message::Ping(Vec::new().into())).map_err(offline) }

    pub fn close(mut self) { let _ = self.ws.close(None); let _ = self.ws.flush(); }
}
