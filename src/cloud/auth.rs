//! Signing in from the app (cloud-sync.md §4.2), and adding a way to sign in to the account
//! (Settings › Sync › 登录方式): Google's page in the system browser with the answer on a loopback
//! port (iOS: the system's sheet with the app's own client), or Sign in with Apple (iOS: the
//! system's sheet; elsewhere app.pawmd.md's page, which hands Apple's answer on to a loopback
//! port, Apple answering only to an https address). `fdl_core::remote::cloud::{signin, local}`
//! do the work, shared with `quiet sync login`. With `PAWMD_CLOUD_TEST_SECRET` and
//! `PAWMD_CLOUD_TEST_EMAIL` set, Google is the service's test sign-in instead (staging only),
//! which is how automated runs sign in.

use super::Provider;
use super::runtime::{Event, background};
use fdl_core::remote::cloud::local::{self, Home};
use fdl_core::remote::cloud::{api, signin};
use fdl_core::remote::{Error, Http};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;

/// How long a sign-in sheet has to come back.
#[cfg(target_os = "ios")]
const WAIT: std::time::Duration = signin::WAIT;

/// What came back: Google's id token, or Sign in with Apple's answer with the raw nonce.
enum Proof { Google(String), Apple(local::Apple) }

type Wait = Box<dyn FnOnce(&dyn Fn() -> bool) -> Result<Proof, Error> + Send>;

/// A sign-in started: the page to open in the browser and (iOS) the URL scheme its sheet closes
/// on (None: nothing to open, the test sign-in or Apple's own sheet), then the wait for its answer.
struct Begun { open: Option<(String, String)>, wait: Wait }

fn begin(provider: Provider, home: &Home, http: &Arc<dyn Http + Send + Sync>) -> Result<Begun, String> {
    // The website's "you can go back to PawMD" (iOS: the sheet closes on its own scheme, `ios_auth`).
    #[cfg(target_os = "ios")]
    let signed_in = crate::ios_auth::DONE_URL.to_string();
    #[cfg(not(target_os = "ios"))]
    let signed_in = format!("{}/signed-in", local::web_base(&home.base));
    match provider {
        Provider::Google => {
            if let Some(t) = signin::test_id_token() { return Ok(Begun { open: None, wait: Box::new(move |_| Ok(Proof::Google(t))) }) }
            // iOS with the app's own client: the answer comes back on the sheet's scheme, traded without a secret.
            #[cfg(target_os = "ios")]
            if let Some(client) = crate::ios_auth::google_client() {
                let m = signin::begin_mobile(&client).map_err(|e| e.to_string())?;
                let open = Some((m.url.clone(), m.scheme.clone()));
                let http = http.clone();
                return Ok(Begun { open, wait: Box::new(move |cancelled| {
                    let t0 = std::time::Instant::now();
                    let callback = loop {
                        if cancelled() { return Err(Error::Other("cancelled".into())) }
                        if let Some(c) = crate::ios_auth::take_callback() { break c }
                        if t0.elapsed() > WAIT { return Err(Error::Other("the sign-in took too long; try again".into())) }
                        std::thread::sleep(std::time::Duration::from_millis(100));
                    };
                    m.finish(&*http, &callback).map(Proof::Google)
                }) });
            }
            let pending = signin::begin().map_err(|e| e.to_string())?;
            #[cfg(target_os = "ios")]
            let scheme = crate::ios_auth::SCHEME.to_string();
            #[cfg(not(target_os = "ios"))]
            let scheme = String::new();
            let open = Some((pending.url.clone(), scheme));
            let http = http.clone();
            Ok(Begun { open, wait: Box::new(move |cancelled| pending.wait(&*http, &signed_in, cancelled).map(Proof::Google)) })
        }
        // iOS: the system's sheet with a fresh nonce's hash (opened here, on the main thread); closing it cancels.
        #[cfg(target_os = "ios")]
        Provider::Apple => {
            let _ = (home, signed_in);
            let (nonce, hash) = signin::apple_nonce();
            if !crate::ios_apple::present(&hash) { return Err("Sign in with Apple isn't available on this device".into()) }
            Ok(Begun { open: None, wait: Box::new(move |cancelled| {
                let t0 = std::time::Instant::now();
                let a = loop {
                    if cancelled() { return Err(Error::Other("cancelled".into())) }
                    if let Some(a) = crate::ios_apple::take() { break a.map_err(Error::Other)? }
                    if t0.elapsed() > WAIT { return Err(Error::Other("the sign-in took too long; try again".into())) }
                    std::thread::sleep(std::time::Duration::from_millis(100));
                };
                Ok(Proof::Apple(local::Apple { identity_token: a.identity_token, authorization_code: a.authorization_code, nonce, name: a.name }))
            }) })
        }
        #[cfg(not(target_os = "ios"))]
        Provider::Apple => {
            let pending = signin::begin_apple(&local::web_base(&home.base)).map_err(|e| e.to_string())?;
            Ok(Begun { open: Some((pending.url.clone(), String::new())), wait: Box::new(move |cancelled| pending.wait(&signed_in, cancelled).map(Proof::Apple)) })
        }
    }
}

/// Starts a sign-in; what to open (see [`Begun`]), or why it can't start (sign-in not set up in
/// this build). The result comes as [`Event::SignedIn`] (`Err("cancelled")` when the person
/// cancelled on the page or sheet); `cancelled` stops the wait.
pub fn sign_in(provider: Provider, home: Home, http: Arc<dyn Http + Send + Sync>, cancelled: Arc<AtomicBool>, tx: Sender<Event>) -> Result<Option<(String, String)>, String> {
    let b = begin(provider, &home, &http)?;
    background("cloud-sign-in", move || {
        let proof = (b.wait)(&|| cancelled.load(Ordering::SeqCst));
        if cancelled.load(Ordering::SeqCst) { return }
        let r = proof.and_then(|p| {
            let user = match p { Proof::Google(t) => local::sign_in(&home, http, &t, local::platform())?, Proof::Apple(a) => local::sign_in_apple(&home, http, &a, local::platform())? };
            Ok((user, home.token().unwrap_or_default()))
        });
        // The closed beta's sentence alone: the page puts it in the person's language.
        let _ = tx.send(Event::SignedIn(r.map_err(|e| match e { Error::Auth(m) if m == api::CLOSED_BETA => m, e => e.to_string() })));
    });
    Ok(b.open)
}

/// Adds a way to sign in to the account signed in with `token`: the same page or sheet as
/// signing in, then the service. The result comes as [`Event::SignIns`]: the account's ways now,
/// or `cancelled`, `in_use` (it signs in to another account that has folders), `has_one` (this
/// account has another of that kind) or what went wrong.
pub fn link(provider: Provider, home: Home, http: Arc<dyn Http + Send + Sync>, token: String, cancelled: Arc<AtomicBool>, tx: Sender<Event>) -> Result<Option<(String, String)>, String> {
    let b = begin(provider, &home, &http)?;
    background("cloud-link", move || {
        let proof = (b.wait)(&|| cancelled.load(Ordering::SeqCst));
        if cancelled.load(Ordering::SeqCst) { return }
        let r = proof.and_then(|p| {
            let mut api = home.api(http, local::platform());
            api.token = Some(token);
            api.link(&match p {
                Proof::Google(id_token) => api::LinkSignIn::Google { id_token },
                Proof::Apple(a) => api::LinkSignIn::Apple { identity_token: a.identity_token, authorization_code: a.authorization_code, nonce: a.nonce, name: a.name },
            })
        });
        let _ = tx.send(Event::SignIns(r.map_err(|e| match e {
            Error::Auth(m) if m == api::LINK_IN_USE => "in_use".into(),
            Error::Auth(m) if m == api::LINK_HAS_ONE => "has_one".into(),
            e => e.to_string(),
        })));
    });
    Ok(b.open)
}
