//! Signing in on the desktop and from the CLI (cloud-sync.md §4.2): Google
//! in the system browser, PKCE (S256), `state` and `nonce`, the answer caught
//! on a 127.0.0.1 port open only for that one callback; the code is traded
//! for Google's id token here, which [`super::local::sign_in`] hands to the
//! service. `quiet sync login --device` uses Google's device flow instead.
//!
//! The desktop client's id is [`GOOGLE_DESKTOP_CLIENT_ID`] or
//! `PAWMD_GOOGLE_DESKTOP_CLIENT_ID`; its secret (not secret for a desktop
//! client, by Google's rules, but kept out of the repository) comes from
//! `PAWMD_GOOGLE_DESKTOP_SECRET` or is built in at compile time from the same
//! variable. On iOS, [`begin_mobile`] uses the app's own "iOS" client instead
//! (no secret; Google sends the answer to the client's reversed id as a URL
//! scheme, which the system's sign-in sheet catches), and Sign in with Apple
//! hands the service Apple's token with the nonce made by [`apple_nonce`].
//! Automated runs sign in with `PAWMD_CLOUD_TEST_SECRET` and
//! `PAWMD_CLOUD_TEST_EMAIL` instead (staging only).

use super::super::{Error, Http, Request, Result};
use super::local::query;
use base64::Engine;
use sha2::Digest;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::time::{Duration, Instant};

/// The "Desktop app" OAuth client (`PawMD desktop`); empty until the maintainer creates it (§4.4).
pub const GOOGLE_DESKTOP_CLIENT_ID: &str = "314653000605-sa5f21o0eo34oc9js7s5qv3qeotsgqf3.apps.googleusercontent.com";
const AUTH: &str = "https://accounts.google.com/o/oauth2/v2/auth";
const TOKEN: &str = "https://oauth2.googleapis.com/token";
const DEVICE: &str = "https://oauth2.googleapis.com/device/code";
/// How long the browser has to come back.
pub const WAIT: Duration = Duration::from_secs(600);

fn env(k: &str) -> Option<String> { std::env::var(k).ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty()) }

/// The desktop client (id, secret), or what is missing in plain words.
pub fn desktop_client() -> Result<(String, String)> {
    let id = env("PAWMD_GOOGLE_DESKTOP_CLIENT_ID").unwrap_or_else(|| GOOGLE_DESKTOP_CLIENT_ID.into());
    let secret = env("PAWMD_GOOGLE_DESKTOP_SECRET").or_else(|| option_env!("PAWMD_GOOGLE_DESKTOP_SECRET").map(str::to_string)).unwrap_or_default();
    // Google answers `invalid_request` to a desktop client's trade without its secret (0.2.2 shipped so): say so before the browser opens.
    if id.is_empty() || secret.is_empty() { return Err(Error::Other("Google sign-in isn't set up in this build yet".into())) }
    Ok((id, secret))
}

/// The id token of the service's test sign-in (staging only), when the environment asks for it.
pub fn test_id_token() -> Option<String> {
    Some(format!("test:{}:{}", env("PAWMD_CLOUD_TEST_SECRET")?, env("PAWMD_CLOUD_TEST_EMAIL")?))
}

fn b64url(b: &[u8]) -> String { base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(b) }

/// 32 random bytes as base64url (uuid's v4 comes from the system's generator).
fn random() -> String { b64url(&[*uuid::Uuid::new_v4().as_bytes(), *uuid::Uuid::new_v4().as_bytes()].concat()) }

/// A browser sign-in under way: the port is open, the browser not yet.
pub struct Pending {
    listener: TcpListener,
    redirect: String,
    verifier: String,
    state: String,
    nonce: String,
    client: (String, String),
    /// Google's page, to open in the browser.
    pub url: String,
}

/// Opens the port and makes Google's address; the caller opens it in the browser and then [`Pending::wait`]s.
pub fn begin() -> Result<Pending> {
    let client = desktop_client()?;
    let listener = TcpListener::bind(("127.0.0.1", 0)).map_err(|e| Error::Local(format!("can't open a port for the sign-in: {e}")))?;
    let port = listener.local_addr().map_err(|e| Error::Local(e.to_string()))?.port();
    let redirect = format!("http://127.0.0.1:{port}");
    let (verifier, state, nonce) = (random(), random(), random());
    let challenge = b64url(&sha2::Sha256::digest(verifier.as_bytes()));
    let url = format!("{AUTH}?client_id={}&redirect_uri={}&response_type=code&scope={}&code_challenge={challenge}&code_challenge_method=S256&state={state}&nonce={nonce}&prompt=select_account",
        query(&client.0), query(&redirect), query("openid email profile"));
    Ok(Pending { listener, redirect, verifier, state, nonce, client, url })
}

/// A sign-in in the system's sheet with an "iOS" OAuth client: Google sends the
/// answer to `<reversed client id>:/oauth2redirect`, the scheme the sheet waits for.
pub struct Mobile {
    client: String,
    redirect: String,
    verifier: String,
    state: String,
    nonce: String,
    /// Google's page, to open in the sheet.
    pub url: String,
    /// The scheme the sheet closes on.
    pub scheme: String,
}

/// The URL scheme Google answers an iOS client on: its id turned round
/// (`123-abc.apps.googleusercontent.com` → `com.googleusercontent.apps.123-abc`).
pub fn reversed_client_id(id: &str) -> String { id.split('.').rev().collect::<Vec<_>>().join(".") }

/// Starts a sign-in with the iOS client `client_id`: PKCE, `state` and `nonce` as on the desktop.
pub fn begin_mobile(client_id: &str) -> Result<Mobile> {
    let client = client_id.trim().to_string();
    if client.is_empty() { return Err(Error::Other("Google sign-in isn't set up in this build yet".into())) }
    let scheme = reversed_client_id(&client);
    let redirect = format!("{scheme}:/oauth2redirect");
    let (verifier, state, nonce) = (random(), random(), random());
    let challenge = b64url(&sha2::Sha256::digest(verifier.as_bytes()));
    let url = format!("{AUTH}?client_id={}&redirect_uri={}&response_type=code&scope={}&code_challenge={challenge}&code_challenge_method=S256&state={state}&nonce={nonce}&prompt=select_account",
        query(&client), query(&redirect), query("openid email profile"));
    Ok(Mobile { client, redirect, verifier, state, nonce, url, scheme })
}

impl Mobile {
    /// The sheet came back on `callback` (`<scheme>:/oauth2redirect?state=…&code=…`): checks
    /// the state, trades the code for the id token (no secret: an iOS client has none) and
    /// checks its nonce.
    pub fn finish(&self, http: &dyn Http, callback: &str) -> Result<String> {
        let p = params(callback);
        let get = |k: &str| p.iter().find(|(x, _)| x == k).map(|(_, v)| v.as_str());
        if get("state") != Some(self.state.as_str()) { return Err(Error::Auth("the sign-in came back for someone else's request".into())) }
        if let Some(e) = get("error") { return Err(Error::Other(if e == "access_denied" { "cancelled".into() } else { format!("Google said {e}") })) }
        let code = get("code").ok_or_else(|| Error::Auth("Google sent no code".into()))?;
        let form = [("code", code), ("client_id", &self.client), ("redirect_uri", &self.redirect), ("grant_type", "authorization_code"), ("code_verifier", &self.verifier)];
        let t = token_call(http, &form)?.map_err(|(e, _)| Error::Auth(format!("Google refused the sign-in: {e}")))?;
        if id_claim(&t, "nonce").as_deref() != Some(self.nonce.as_str()) { return Err(Error::Auth("the sign-in came back for someone else's request".into())) }
        Ok(t)
    }
}

/// Sign in with Apple in the browser, on the desktop: app.pawmd.md's `/auth/apple` with the
/// website's Services ID (Apple sends its answer only to an https address, never to a port here),
/// which hands Apple's answer on to this port; the raw nonce stays here, Apple sees its hash.
pub struct ApplePending {
    listener: TcpListener,
    state: String,
    nonce: String,
    /// app.pawmd.md's page, to open in the browser.
    pub url: String,
}

/// Opens the port and makes the website's address (`web`: its origin, [`super::local::web_base`]).
pub fn begin_apple(web: &str) -> Result<ApplePending> {
    let listener = TcpListener::bind(("127.0.0.1", 0)).map_err(|e| Error::Local(format!("can't open a port for the sign-in: {e}")))?;
    let port = listener.local_addr().map_err(|e| Error::Local(e.to_string()))?.port();
    let (nonce, hash) = apple_nonce();
    let state = random();
    let url = format!("{}/auth/apple?desktop={port}&state={state}&nonce_hash={hash}", web.trim_end_matches('/'));
    Ok(ApplePending { listener, state, nonce, url })
}

impl ApplePending {
    /// Waits for the website's hand-over (`/apple?state=…&id_token=…&code=…&name=…`, or `error=`);
    /// the answer for [`super::local::sign_in_apple`], with the raw nonce. The browser goes on to `signed_in`.
    pub fn wait(self, signed_in: &str, cancelled: &dyn Fn() -> bool) -> Result<super::local::Apple> {
        let nonce = self.nonce.clone();
        catch(&self.listener, &self.state, cancelled, |s, get| {
            if let Some(e) = get("error") {
                let cancelled = e == "cancelled";
                answer(s, "302 Found", &format!("Location: {signed_in}?error={}\r\n", if cancelled { "cancelled" } else { "apple" }), "Signing in didn't finish. Go back to PawMD to try again.");
                return Some(Err(Error::Other(if cancelled { "cancelled".into() } else { format!("Apple said {e}") })));
            }
            let Some(identity_token) = get("id_token").filter(|t| !t.is_empty()) else { answer(s, "400 Bad Request", "", "Something went wrong. Try again in PawMD."); return None };
            answer(s, "302 Found", &format!("Location: {signed_in}\r\n"), "You can go back to PawMD now.");
            Some(Ok(super::local::Apple { identity_token, authorization_code: get("code").unwrap_or_default(), nonce: nonce.clone(), name: get("name").filter(|n| !n.is_empty()) }))
        })
    }
}

/// Sign in with Apple's nonce: the raw one (sent to the service) and its SHA-256 in hex
/// (put in Apple's request; Apple's token carries it, the service compares the two).
pub fn apple_nonce() -> (String, String) {
    let raw = random();
    let hash = sha2::Sha256::digest(raw.as_bytes()).iter().map(|b| format!("{b:02x}")).collect();
    (raw, hash)
}

const PAGE: &str = "<!doctype html><meta charset=utf-8><title>PawMD</title><body style=\"font:16px -apple-system,system-ui,sans-serif;display:grid;place-items:center;height:90vh;color:#222\"><p>";

fn answer(mut s: &TcpStream, status: &str, extra: &str, body: &str) {
    let page = format!("{PAGE}{body}</p>");
    let _ = write!(s, "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\nCache-Control: no-store\r\n{extra}\r\n{page}", page.len());
}

/// What a `GET /?…` callback carried.
fn params(target: &str) -> Vec<(String, String)> {
    let q = target.split_once('?').map_or("", |(_, q)| q);
    q.split('&').filter_map(|kv| kv.split_once('=')).map(|(k, v)| (unescape(k), unescape(v))).collect()
}

fn unescape(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = vec![];
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'+' => out.push(b' '),
            b'%' if i + 2 < b.len() && b[i + 1].is_ascii_hexdigit() && b[i + 2].is_ascii_hexdigit() => {
                out.push(u8::from_str_radix(std::str::from_utf8(&b[i + 1..i + 3]).unwrap_or("0"), 16).unwrap_or(0));
                i += 2;
            }
            c => out.push(c),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Waits on `listener` for the browser's `GET` with `state` (others are turned away, the port stays
/// open) and hands its parameters to `f`, which answers the browser and says whether that was the
/// end (Some) or to wait on (None). `cancelled()` is asked every tenth of a second.
fn catch<T>(listener: &TcpListener, state: &str, cancelled: &dyn Fn() -> bool, mut f: impl FnMut(&TcpStream, &dyn Fn(&str) -> Option<String>) -> Option<Result<T>>) -> Result<T> {
    listener.set_nonblocking(true).map_err(|e| Error::Local(e.to_string()))?;
    let start = Instant::now();
    loop {
        if cancelled() { return Err(Error::Other("cancelled".into())) }
        if start.elapsed() > WAIT { return Err(Error::Other("the sign-in took too long; try again".into())) }
        let s = match listener.accept() {
            Ok((s, _)) => s,
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => { std::thread::sleep(Duration::from_millis(100)); continue }
            Err(e) => return Err(Error::Local(e.to_string())),
        };
        let _ = s.set_nonblocking(false);
        let _ = s.set_read_timeout(Some(Duration::from_secs(5)));
        let mut buf = vec![0u8; 16384];
        let mut n = 0;
        while n < buf.len() {
            match (&s).read(&mut buf[n..]) { Ok(0) | Err(_) => break, Ok(k) => { n += k; if buf[..n].windows(4).any(|w| w == b"\r\n\r\n") { break } } }
        }
        let head = String::from_utf8_lossy(&buf[..n]);
        let target = head.lines().next().and_then(|l| l.strip_prefix("GET ")).and_then(|l| l.split(' ').next()).unwrap_or("");
        let p = params(target);
        let get = |k: &str| p.iter().find(|(x, _)| x == k).map(|(_, v)| v.clone());
        if get("state").as_deref() != Some(state) { answer(&s, "404 Not Found", "", "Not here."); continue }
        if let Some(r) = f(&s, &get) { return r }
    }
}

impl Pending {
    /// Waits for Google's callback with the right `state`, trades the code for the id token and
    /// checks its nonce. `signed_in` is where the browser goes after (the website's "you can go
    /// back to PawMD"); `cancelled()` is asked every tenth of a second.
    pub fn wait(self, http: &dyn Http, signed_in: &str, cancelled: &dyn Fn() -> bool) -> Result<String> {
        catch(&self.listener, &self.state, cancelled, |s, get| {
            if let Some(e) = get("error") {
                answer(s, "200 OK", "", "Signing in was cancelled. You can close this tab and try again in PawMD.");
                return Some(Err(Error::Other(if e == "access_denied" { "cancelled".into() } else { format!("Google said {e}") })));
            }
            let Some(code) = get("code") else { answer(s, "400 Bad Request", "", "Something went wrong. Try again in PawMD."); return None };
            let token = self.exchange(http, &code);
            match &token {
                Ok(_) => answer(s, "302 Found", &format!("Location: {signed_in}\r\n"), "You can go back to PawMD now."),
                Err(_) => answer(s, "200 OK", "", "Signing in didn't work. Go back to PawMD to try again."),
            }
            Some(token)
        })
    }

    fn exchange(&self, http: &dyn Http, code: &str) -> Result<String> {
        let form = [("code", code), ("client_id", &self.client.0), ("client_secret", &self.client.1), ("redirect_uri", &self.redirect), ("grant_type", "authorization_code"), ("code_verifier", &self.verifier)];
        let t = token_call(http, &form)?.map_err(|(e, _)| Error::Auth(format!("Google refused the sign-in: {e}")))?;
        if id_claim(&t, "nonce").as_deref() != Some(self.nonce.as_str()) { return Err(Error::Auth("the sign-in came back for someone else's request".into())) }
        Ok(t)
    }
}

fn form(fields: &[(&str, &str)]) -> Vec<u8> { fields.iter().filter(|(_, v)| !v.is_empty()).map(|(k, v)| format!("{k}={}", query(v).replace('/', "%2F"))).collect::<Vec<_>>().join("&").into_bytes() }

/// A call to Google's token endpoint: the id token, or Google's error code and its body.
fn token_call(http: &dyn Http, fields: &[(&str, &str)]) -> Result<std::result::Result<String, (String, serde_json::Value)>> {
    let r = http.send(Request { method: "POST".into(), url: TOKEN.into(), headers: vec![("Content-Type".into(), "application/x-www-form-urlencoded".into())], body: Some(form(fields)) })?;
    let v: serde_json::Value = serde_json::from_slice(&r.body).unwrap_or_default();
    if let Some(t) = v["id_token"].as_str() && r.status == 200 { return Ok(Ok(t.to_string())) }
    Ok(Err((v["error"].as_str().unwrap_or("error").to_string(), v)))
}

/// A claim of a JWT's payload (unchecked: the service checks the signature).
fn id_claim(jwt: &str, k: &str) -> Option<String> {
    let p = jwt.split('.').nth(1)?;
    let v: serde_json::Value = serde_json::from_slice(&base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(p.trim_end_matches('=')).ok()?).ok()?;
    v[k].as_str().map(str::to_string)
}

/// Google's device flow, for a machine without a browser: `show(url, code)`
/// tells the person where to go and what to type; then this waits.
/// `PAWMD_GOOGLE_DEVICE_CLIENT_ID` / `_SECRET` name a "TVs and limited input" client; else the desktop one.
pub fn device_flow(http: &dyn Http, show: &dyn Fn(&str, &str)) -> Result<String> {
    let (id, secret) = match env("PAWMD_GOOGLE_DEVICE_CLIENT_ID") { Some(id) => (id, env("PAWMD_GOOGLE_DEVICE_SECRET").unwrap_or_default()), None => desktop_client()? };
    let r = http.send(Request { method: "POST".into(), url: DEVICE.into(), headers: vec![("Content-Type".into(), "application/x-www-form-urlencoded".into())], body: Some(form(&[("client_id", &id), ("scope", "openid email profile")])) })?;
    let v: serde_json::Value = serde_json::from_slice(&r.body).unwrap_or_default();
    let (Some(device), Some(code), Some(url)) = (v["device_code"].as_str(), v["user_code"].as_str(), v["verification_url"].as_str()) else {
        return Err(Error::Auth(format!("Google refused the device sign-in: {}", v["error"].as_str().unwrap_or("error"))));
    };
    show(url, code);
    let mut every = v["interval"].as_u64().unwrap_or(5).max(1);
    let until = Instant::now() + Duration::from_secs(v["expires_in"].as_u64().unwrap_or(900));
    while Instant::now() < until {
        std::thread::sleep(Duration::from_secs(every));
        match token_call(http, &[("client_id", &id), ("client_secret", &secret), ("device_code", device), ("grant_type", "urn:ietf:params:oauth:grant-type:device_code")])? {
            Ok(t) => return Ok(t),
            Err((e, _)) if e == "authorization_pending" => {}
            Err((e, _)) if e == "slow_down" => every += 5,
            Err((e, _)) => return Err(Error::Auth(format!("Google refused the device sign-in: {e}"))),
        }
    }
    Err(Error::Other("the code ran out; try again".into()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn callbacks_are_read() {
        assert_eq!(params("/?state=a%2Bb&code=4%2F0Ab_c&scope=openid+email"), vec![("state".into(), "a+b".into()), ("code".into(), "4/0Ab_c".into()), ("scope".into(), "openid email".into())]);
        assert_eq!(unescape("%E4%B8%AD%"), "中%");
        assert_eq!(String::from_utf8(form(&[("a", "x/y z"), ("b", "")])).unwrap(), "a=x%2Fy%20z");
    }

    #[test]
    fn ios_clients_answer_on_their_reversed_id() {
        assert_eq!(reversed_client_id("314-abc.apps.googleusercontent.com"), "com.googleusercontent.apps.314-abc");
        let m = begin_mobile("314-abc.apps.googleusercontent.com").unwrap();
        assert_eq!(m.scheme, "com.googleusercontent.apps.314-abc");
        assert!(m.url.contains("redirect_uri=com.googleusercontent.apps.314-abc%3A/oauth2redirect"), "{}", m.url);
        assert!(m.url.contains("code_challenge_method=S256") && !m.url.contains("client_secret"));
        assert!(begin_mobile(" ").is_err());
    }

    /// The sheet's answer: wrong state and errors refused; the code traded without a secret.
    #[test]
    fn the_sheets_answer_is_traded_without_a_secret() {
        struct Google(String);
        impl Http for Google {
            fn send(&self, req: Request) -> Result<super::super::super::Response> {
                let body = String::from_utf8(req.body.unwrap()).unwrap();
                assert!(body.contains("code=good") && body.contains("code_verifier=") && !body.contains("client_secret"), "{body}");
                assert!(body.contains("redirect_uri=com.googleusercontent.apps.c"), "{body}");
                let jwt = format!("h.{}.s", b64url(format!(r#"{{"nonce":"{}"}}"#, self.0).as_bytes()));
                Ok(super::super::super::Response { status: 200, headers: vec![], body: serde_json::to_vec(&serde_json::json!({ "id_token": jwt })).unwrap() })
            }
        }
        let m = begin_mobile("c.apps.googleusercontent.com").unwrap();
        let g = Google(m.nonce.clone());
        let base = format!("{}:/oauth2redirect", m.scheme);
        assert!(m.finish(&g, &format!("{base}?state=wrong&code=good")).is_err());
        assert!(matches!(m.finish(&g, &format!("{base}?state={}&error=access_denied", m.state)), Err(Error::Other(e)) if e == "cancelled"));
        let t = m.finish(&g, &format!("{base}?state={}&code=good", m.state)).unwrap();
        assert_eq!(id_claim(&t, "nonce").as_deref(), Some(m.nonce.as_str()));
        assert!(m.finish(&Google("other".into()), &format!("{base}?state={}&code=good", m.state)).is_err());
    }

    #[test]
    fn apples_nonce_is_its_sha256() {
        let (raw, hash) = apple_nonce();
        assert_eq!(hash.len(), 64);
        assert_eq!(hash, sha2::Sha256::digest(raw.as_bytes()).iter().map(|b| format!("{b:02x}")).collect::<String>());
        assert_ne!(apple_nonce().0, raw);
    }

    #[test]
    fn nonces_are_read_from_the_id_token() {
        let jwt = format!("h.{}.s", b64url(br#"{"nonce":"n1","email":"a@b"}"#));
        assert_eq!(id_claim(&jwt, "nonce").as_deref(), Some("n1"));
        assert_eq!(id_claim("x", "nonce"), None);
    }

    /// The loopback answers only the callback carrying its state, then trades the code.
    #[test]
    fn the_loopback_takes_one_callback_with_its_state() {
        struct Google(&'static str);
        impl Http for Google {
            fn send(&self, req: Request) -> Result<super::super::super::Response> {
                assert_eq!(req.url, TOKEN);
                let body = String::from_utf8(req.body.unwrap()).unwrap();
                assert!(body.contains("code=good") && body.contains("code_verifier="), "{body}");
                let nonce = self.0;
                let jwt = format!("h.{}.s", b64url(format!(r#"{{"nonce":"{nonce}"}}"#).as_bytes()));
                Ok(super::super::super::Response { status: 200, headers: vec![], body: serde_json::to_vec(&serde_json::json!({ "id_token": jwt })).unwrap() })
            }
        }
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let p = Pending { listener, redirect: format!("http://127.0.0.1:{port}"), verifier: random(), state: "st".into(), nonce: "nn".into(), client: ("id".into(), "".into()), url: String::new() };
        let browser = std::thread::spawn(move || {
            let get = |path: &str| {
                let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
                write!(s, "GET {path} HTTP/1.1\r\nHost: x\r\n\r\n").unwrap();
                let mut r = String::new();
                let _ = s.read_to_string(&mut r);
                r
            };
            assert!(get("/favicon.ico").starts_with("HTTP/1.1 404"));
            assert!(get("/?state=wrong&code=bad").starts_with("HTTP/1.1 404"));
            let ok = get("/?state=st&code=good");
            assert!(ok.starts_with("HTTP/1.1 302") && ok.contains("Location: https://app.example/signed-in"), "{ok}");
        });
        let t = p.wait(&Google("nn"), "https://app.example/signed-in", &|| false).unwrap();
        assert_eq!(id_claim(&t, "nonce").as_deref(), Some("nn"));
        browser.join().unwrap();
    }

    /// Sign in with Apple on the desktop: the website's address carries the port, the state and the
    /// nonce's hash; its hand-over comes back with the raw nonce added, the browser goes on.
    #[test]
    fn apple_comes_back_through_the_website() {
        let p = begin_apple("https://app.example/").unwrap();
        let port = p.listener.local_addr().unwrap().port();
        assert!(p.url.starts_with(&format!("https://app.example/auth/apple?desktop={port}&state=")), "{}", p.url);
        let hash: String = sha2::Sha256::digest(p.nonce.as_bytes()).iter().map(|b| format!("{b:02x}")).collect();
        assert!(p.url.ends_with(&format!("&nonce_hash={hash}")));
        let (state, nonce) = (p.state.clone(), p.nonce.clone());
        let browser = std::thread::spawn(move || {
            let get = |path: &str| {
                let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
                write!(s, "GET {path} HTTP/1.1\r\nHost: x\r\n\r\n").unwrap();
                let mut r = String::new();
                let _ = s.read_to_string(&mut r);
                r
            };
            assert!(get("/apple?state=wrong&id_token=a.b.c").starts_with("HTTP/1.1 404"));
            assert!(get(&format!("/apple?state={state}&code=c")).starts_with("HTTP/1.1 400"));
            let ok = get(&format!("/apple?state={state}&id_token=h.p.s&code=c1&name=Han+Meimei"));
            assert!(ok.starts_with("HTTP/1.1 302") && ok.contains("Location: https://app.example/signed-in\r\n"), "{ok}");
        });
        let a = p.wait("https://app.example/signed-in", &|| false).unwrap();
        browser.join().unwrap();
        assert_eq!((a.identity_token.as_str(), a.authorization_code.as_str(), a.nonce.as_str(), a.name.as_deref()), ("h.p.s", "c1", nonce.as_str(), Some("Han Meimei")));
        // Cancelled on Apple's page: the browser hears so on the website.
        let p = begin_apple("https://app.example").unwrap();
        let port = p.listener.local_addr().unwrap().port();
        let state = p.state.clone();
        let browser = std::thread::spawn(move || {
            let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
            write!(s, "GET /apple?state={state}&error=cancelled HTTP/1.1\r\nHost: x\r\n\r\n").unwrap();
            let mut r = String::new();
            let _ = s.read_to_string(&mut r);
            assert!(r.contains("Location: https://app.example/signed-in?error=cancelled"), "{r}");
        });
        assert!(matches!(p.wait("https://app.example/signed-in", &|| false), Err(Error::Other(e)) if e == "cancelled"));
        browser.join().unwrap();
    }
}
