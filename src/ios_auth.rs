//! Signing in on iOS (cloud-sync.md §4.2): Google's page in an
//! ASWebAuthenticationSession sheet over the app instead of the system
//! browser. With the app's "iOS" OAuth client (`QuietGoogleIOSClientID` in
//! Info.plist, from packaging/ios/Config) Google answers on the client's
//! reversed id as a URL scheme: the sheet closes on it and hands the answer
//! here ([`take_callback`]), and `signin::Mobile` trades it without a secret.
//! Development builds without that client fall back to the desktop's sign-in:
//! the answer on a 127.0.0.1 port, which then sends the sheet to
//! `pawmd://signed-in` to close it.
//!
//! Only the browser part is here; Sign in with Apple has its own sheet (`ios_apple`).
//!
//! The classes come from the Objective-C runtime by name
//! (AuthenticationServices is linked below), which spares a bindings crate.

use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject, AnyProtocol, ClassBuilder, NSObject, Sel};
use objc2::{ClassType, msg_send, sel};
use objc2_foundation::{NSError, NSString, NSURL};
use std::cell::RefCell;
use std::sync::atomic::{AtomicBool, Ordering};

#[link(name = "AuthenticationServices", kind = "framework")]
unsafe extern "C" {}

/// The scheme the sheet closes on, and the page the port sends it to after the trade.
pub const SCHEME: &str = "pawmd";
pub const DONE_URL: &str = "pawmd://signed-in";

thread_local! {
    /// The sheet up now and its presentation anchor (the session holds the anchor weakly).
    static SHEET: RefCell<Option<(Retained<AnyObject>, Retained<AnyObject>)>> = const { RefCell::new(None) };
}

/// The person closed the sheet (取消, or swiped it away) before signing in.
static CLOSED: AtomicBool = AtomicBool::new(false);

/// Whether the sheet was closed without signing in since the last ask (the runtime
/// then drops the sign-in waiting on the port).
pub fn take_closed() -> bool { CLOSED.swap(false, Ordering::SeqCst) }

/// A sheet (this one or Sign in with Apple's) was closed without signing in.
pub fn mark_closed() { CLOSED.store(true, Ordering::SeqCst) }

/// The URL the sheet closed on (Google's answer, with an iOS client), for the waiting sign-in.
static CALLBACK: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);

/// The answer the sheet came back with, once (any thread).
pub fn take_callback() -> Option<String> { CALLBACK.lock().ok()?.take() }

/// The kind of device, "iPhone" or "iPad" (`UIDevice.model`): this device's name in other
/// devices' conflict notes. The user's own name for it needs an entitlement since iOS 16.
pub fn device_model() -> Option<String> {
    unsafe {
        let cls = AnyClass::get(c"UIDevice")?;
        let d: *mut AnyObject = msg_send![cls, currentDevice];
        if d.is_null() { return None }
        let m: *mut AnyObject = msg_send![d, model];
        let s = m.cast::<NSString>().as_ref()?.to_string();
        (!s.trim().is_empty()).then(|| s.trim().to_string())
    }
}

/// A string of the app's Info.plist (None when missing or empty).
pub fn info(key: &str) -> Option<String> {
    unsafe {
        let cls = AnyClass::get(c"NSBundle")?;
        let bundle: *mut AnyObject = msg_send![cls, mainBundle];
        if bundle.is_null() { return None }
        let v: *mut AnyObject = msg_send![bundle, objectForInfoDictionaryKey: &*NSString::from_str(key)];
        let s = v.cast::<NSString>().as_ref()?;
        let s = s.to_string();
        // An unset build variable stays as `$(NAME)` in a hand-assembled bundle.
        (!s.trim().is_empty() && !s.starts_with("$(")).then(|| s.trim().to_string())
    }
}

/// The iOS OAuth client of Google sign-in, when this build has one.
pub fn google_client() -> Option<String> { info("QuietGoogleIOSClientID") }

/// The app's key window, where the sheet hangs.
pub(crate) fn key_window() -> *mut AnyObject {
    unsafe {
        let Some(app_cls) = AnyClass::get(c"UIApplication") else { return std::ptr::null_mut() };
        let app: *mut AnyObject = msg_send![app_cls, sharedApplication];
        if app.is_null() { return std::ptr::null_mut() }
        let scenes: *mut AnyObject = msg_send![app, connectedScenes];
        let all: *mut AnyObject = msg_send![scenes, allObjects];
        let n: usize = msg_send![all, count];
        let mut fallback: *mut AnyObject = std::ptr::null_mut();
        for i in 0..n {
            let scene: *mut AnyObject = msg_send![all, objectAtIndex: i];
            let Some(ws) = AnyClass::get(c"UIWindowScene") else { continue };
            let is: bool = msg_send![scene, isKindOfClass: ws];
            if !is { continue }
            let key: *mut AnyObject = msg_send![scene, keyWindow];
            if !key.is_null() { return key }
            let windows: *mut AnyObject = msg_send![scene, windows];
            let first: *mut AnyObject = msg_send![windows, firstObject];
            if fallback.is_null() { fallback = first }
        }
        fallback
    }
}

extern "C-unwind" fn anchor(_this: &AnyObject, _sel: Sel, _session: *mut AnyObject) -> *mut AnyObject { key_window() }

/// `QuietSignInAnchor`: answers the session's "where do I hang?" with the key window.
fn anchor_class() -> &'static AnyClass {
    if let Some(c) = AnyClass::get(c"QuietSignInAnchor") { return c }
    let mut b = ClassBuilder::new(c"QuietSignInAnchor", NSObject::class()).expect("QuietSignInAnchor");
    if let Some(p) = AnyProtocol::get(c"ASWebAuthenticationPresentationContextProviding") { b.add_protocol(p); }
    // SAFETY: the signature matches `presentationAnchorForWebAuthenticationSession:` (an object in, a UIWindow out).
    unsafe { b.add_method(sel!(presentationAnchorForWebAuthenticationSession:), anchor as extern "C-unwind" fn(_, _, _) -> _); }
    b.register()
}

/// Shows Google's page `url` in the sign-in sheet, closing on `scheme`. The URL it
/// closes on is kept for [`take_callback`] (an iOS client's answer; with the desktop's
/// sign-in the answer came through the loopback port and the URL is only the sheet's
/// way out); closed early, [`take_closed`] says so. Main thread only. False when the
/// sheet can't open.
pub fn present(url: &str, scheme: &str) -> bool {
    close();
    CLOSED.store(false, Ordering::SeqCst);
    if let Ok(mut c) = CALLBACK.lock() { *c = None }
    let Some(cls) = AnyClass::get(c"ASWebAuthenticationSession") else { return false };
    let Some(ns_url) = NSURL::URLWithString(&NSString::from_str(url)) else { return false };
    let scheme = NSString::from_str(scheme);
    let done = block2::RcBlock::new(|url: *mut NSURL, err: *mut NSError| {
        // ASWebAuthenticationSessionErrorCodeCanceledLogin (1): the person closed it.
        if let Some(e) = unsafe { err.as_ref() } && e.code() == 1 { CLOSED.store(true, Ordering::SeqCst) }
        if let Some(u) = unsafe { url.as_ref() } && let Some(s) = u.absoluteString() && let Ok(mut c) = CALLBACK.lock() { *c = Some(s.to_string()) }
        SHEET.with_borrow_mut(|s| *s = None);
    });
    unsafe {
        let session: *mut AnyObject = msg_send![cls, alloc];
        let session: *mut AnyObject = msg_send![session, initWithURL: &*ns_url, callbackURLScheme: &*scheme, completionHandler: &*done];
        let Some(session) = Retained::from_raw(session) else { return false };
        let a: *mut AnyObject = msg_send![anchor_class(), new];
        let Some(a) = Retained::from_raw(a) else { return false };
        let _: () = msg_send![&*session, setPresentationContextProvider: &*a];
        // Google's own sign-in in Safari carries over, so a person signed in there picks an account and goes on.
        let _: () = msg_send![&*session, setPrefersEphemeralWebBrowserSession: false];
        let started: bool = msg_send![&*session, start];
        if !started { return false }
        SHEET.with_borrow_mut(|s| *s = Some((session, a)));
    }
    true
}

/// Closes the sheet if it is up (取消 in the app while it waits).
pub fn close() {
    if let Some((session, _)) = SHEET.with_borrow_mut(|s| s.take()) {
        unsafe { let _: () = msg_send![&*session, cancel]; }
    }
}
