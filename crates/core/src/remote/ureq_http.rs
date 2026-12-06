//! [`Http`] that keeps connections open (ureq over rustls), for cloud sync:
//! a sync is several small requests in a row, and a TLS handshake for each,
//! as [`CurlHttp`](super::CurlHttp) does, costs a second apiece far away.

use super::{Error, Http, Request, Response, Result};
use std::time::Duration;

pub struct UreqHttp { agent: ureq::Agent }

/// The largest body read back: one object or batch is at most 32 MB.
const MAX_BODY: u64 = 40 * 1024 * 1024;

impl UreqHttp {
    /// `proxy`: `http://host:port` (the system's, which the app reads); None
    /// takes `HTTPS_PROXY` / `ALL_PROXY` from the environment.
    pub fn new(proxy: Option<&str>) -> Self {
        let proxy = match proxy { Some(p) => ureq::Proxy::new(p).ok(), None => ureq::Proxy::try_from_env() };
        let agent = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .https_only(true)
            .proxy(proxy)
            .timeout_connect(Some(Duration::from_secs(15)))
            // Kept between syncs (a pause of a few seconds) to skip a new TLS handshake, 1–2 s through a proxy; one a proxy dropped meanwhile is retried (`send`).
            .max_idle_age(Duration::from_secs(55))
            .timeout_global(Some(Duration::from_secs(300)))
            .user_agent(concat!("PawMD/", env!("CARGO_PKG_VERSION")))
            .build();
        UreqHttp { agent: agent.into() }
    }

    /// Plain `http://` allowed too: a local `wrangler dev`.
    pub fn local() -> Self {
        let agent = ureq::Agent::config_builder().http_status_as_error(false).proxy(None).timeout_global(Some(Duration::from_secs(300))).build();
        UreqHttp { agent: agent.into() }
    }
}

impl Http for UreqHttp {
    /// A kept-open connection the server has since closed fails at once:
    /// tried again once on a fresh one. Safe for this API: object uploads
    /// are idempotent and a repeated head move is refused as moved.
    fn send(&self, req: Request) -> Result<Response> { self.send_counted(req, &|_| {}) }

    fn send_counted(&self, req: Request, sent: &dyn Fn(u64)) -> Result<Response> {
        let stale = |r: &Result<Response>| matches!(r, Err(Error::Offline(m)) if m.contains("end of file") || m.contains("reset") || m.contains("broken pipe"));
        let (method, path) = (req.method.clone(), req.url.split_once("://").and_then(|(_, r)| r.find('/').map(|i| r[i..].to_string())).unwrap_or_default());
        let t = web_time::Instant::now();
        let mut r = self.once(req.clone(), sent);
        for _ in 0..2 { if !stale(&r) { break } r = self.once(req.clone(), sent) }
        // `PAWMD_CLOUD_TRACE=1`: each request and how long it took, on stderr.
        if std::env::var_os("PAWMD_CLOUD_TRACE").is_some() {
            let what = match &r { Ok(x) => x.status.to_string(), Err(e) => e.to_string() };
            eprintln!("[cloud] {method} {} {what} {} ms", path.split('?').next().unwrap_or(""), t.elapsed().as_millis());
        }
        r
    }
}

impl UreqHttp {
    fn once(&self, req: Request, counted: &dyn Fn(u64)) -> Result<Response> {
        let mut b = ureq::http::Request::builder().method(req.method.as_str()).uri(&req.url);
        for (k, v) in &req.headers { b = b.header(k, v) }
        let sent = match req.body {
            // Read out as it is written to the connection, so a long upload can say how far it has got.
            Some(body) => {
                b = b.header("Content-Length", body.len().to_string());
                let mut reader = Counted { body: std::io::Cursor::new(body), sent: counted, at: 0 };
                self.agent.run(b.body(ureq::SendBody::from_reader(&mut reader)).map_err(|e| Error::Other(e.to_string()))?)
            }
            None => self.agent.run(b.body(()).map_err(|e| Error::Other(e.to_string()))?),
        };
        let mut r = sent.map_err(offline)?;
        let status = r.status().as_u16();
        let headers = r.headers().iter().map(|(k, v)| (k.to_string(), v.to_str().unwrap_or("").to_string())).collect();
        let body = r.body_mut().with_config().limit(MAX_BODY).read_to_vec().map_err(offline)?;
        Ok(Response { status, headers, body })
    }
}

/// A request body that counts what has been read out of it.
struct Counted<'a> { body: std::io::Cursor<Vec<u8>>, sent: &'a dyn Fn(u64), at: u64 }
impl std::io::Read for Counted<'_> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = self.body.read(buf)?;
        if n > 0 { self.at += n as u64; (self.sent)(self.at) }
        Ok(n)
    }
}

fn offline(e: ureq::Error) -> Error {
    match e {
        ureq::Error::Io(_) | ureq::Error::Timeout(_) | ureq::Error::HostNotFound | ureq::Error::ConnectionFailed | ureq::Error::Tls(_) | ureq::Error::Protocol(_) => Error::Offline(e.to_string()),
        e => Error::Other(e.to_string()),
    }
}
