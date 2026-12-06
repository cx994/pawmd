//! Sign in with Apple on iOS (App Review 4.8; docs/mobile/RELEASE-DECISIONS.md): the system's
//! sheet (ASAuthorizationController with an Apple ID request for the name and email), the
//! request carrying the SHA-256 of a nonce made for it (`signin::apple_nonce`). What the sheet
//! gives (the identity token, the authorization code, the name the first time) waits here for
//! the sign-in thread ([`take`]), which hands it to the service with the raw nonce.
//!
//! The classes come from the Objective-C runtime by name, as in `ios_auth`.

use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject, AnyProtocol, ClassBuilder, NSObject, Sel};
use objc2::{ClassType, msg_send, sel};
use objc2_foundation::{NSArray, NSData, NSError, NSString};
use std::cell::RefCell;
use std::sync::Mutex;

/// What the sheet gave.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Answer { pub identity_token: String, pub authorization_code: String, pub name: Option<String> }

/// The sheet's result, for the waiting sign-in: an answer, or why not.
static RESULT: Mutex<Option<Result<Answer, String>>> = Mutex::new(None);

/// The sheet's result, once (any thread).
pub fn take() -> Option<Result<Answer, String>> { RESULT.lock().ok()?.take() }

fn put(r: Result<Answer, String>) { if let Ok(mut s) = RESULT.lock() { *s = Some(r) } }

thread_local! {
    /// The controller up now and its delegate (the controller holds its delegate weakly).
    static SHEET: RefCell<Option<(Retained<AnyObject>, Retained<AnyObject>)>> = const { RefCell::new(None) };
}

unsafe extern "C" {
    static ASAuthorizationScopeFullName: &'static NSString;
    static ASAuthorizationScopeEmail: &'static NSString;
}

fn text(data: *mut NSData) -> String {
    unsafe { data.as_ref() }.map(|d| String::from_utf8_lossy(&d.to_vec()).into_owned()).unwrap_or_default()
}

fn string(o: *mut AnyObject) -> Option<String> {
    let s = unsafe { o.cast::<NSString>().as_ref() }?.to_string();
    (!s.trim().is_empty()).then(|| s.trim().to_string())
}

extern "C-unwind" fn completed(_this: &AnyObject, _sel: Sel, _controller: *mut AnyObject, authorization: *mut AnyObject) {
    let r = unsafe {
        let credential: *mut AnyObject = msg_send![authorization, credential];
        let Some(cls) = AnyClass::get(c"ASAuthorizationAppleIDCredential") else { return put(Err("Sign in with Apple isn't available".into())) };
        let is: bool = !credential.is_null() && msg_send![credential, isKindOfClass: cls];
        if !is { return put(Err("Sign in with Apple gave no Apple ID".into())) }
        let token: *mut NSData = msg_send![credential, identityToken];
        let code: *mut NSData = msg_send![credential, authorizationCode];
        let full: *mut AnyObject = msg_send![credential, fullName];
        // Given name first, as the system shows it in this language (only the first authorization has one).
        let name = (!full.is_null()).then(|| {
            let given: *mut AnyObject = msg_send![full, givenName];
            let family: *mut AnyObject = msg_send![full, familyName];
            [string(given), string(family)].into_iter().flatten().collect::<Vec<_>>().join(" ")
        }).filter(|n| !n.is_empty());
        Answer { identity_token: text(token), authorization_code: text(code), name }
    };
    SHEET.with_borrow_mut(|s| *s = None);
    put(if r.identity_token.is_empty() { Err("Sign in with Apple gave no token".into()) } else { Ok(r) });
}

extern "C-unwind" fn failed(_this: &AnyObject, _sel: Sel, _controller: *mut AnyObject, error: *mut NSError) {
    SHEET.with_borrow_mut(|s| *s = None);
    // ASAuthorizationErrorCanceled (1001): the person closed the sheet.
    let code = unsafe { error.as_ref() }.map(|e| e.code()).unwrap_or(0);
    if code == 1001 { crate::ios_auth::mark_closed(); return put(Err("cancelled".into())) }
    let msg = unsafe { error.as_ref() }.map(|e| e.localizedDescription().to_string()).unwrap_or_default();
    put(Err(format!("Sign in with Apple didn't work ({code}): {msg}")));
}

extern "C-unwind" fn anchor(_this: &AnyObject, _sel: Sel, _controller: *mut AnyObject) -> *mut AnyObject { crate::ios_auth::key_window() }

/// `QuietAppleSignIn`: the controller's delegate and presentation context.
fn delegate_class() -> &'static AnyClass {
    if let Some(c) = AnyClass::get(c"QuietAppleSignIn") { return c }
    let mut b = ClassBuilder::new(c"QuietAppleSignIn", NSObject::class()).expect("QuietAppleSignIn");
    for p in [c"ASAuthorizationControllerDelegate", c"ASAuthorizationControllerPresentationContextProviding"] {
        if let Some(p) = AnyProtocol::get(p) { b.add_protocol(p); }
    }
    // SAFETY: the signatures match the protocols' methods (objects in; nothing, or a UIWindow, out).
    unsafe {
        b.add_method(sel!(authorizationController:didCompleteWithAuthorization:), completed as extern "C-unwind" fn(_, _, _, _));
        b.add_method(sel!(authorizationController:didCompleteWithError:), failed as extern "C-unwind" fn(_, _, _, _));
        b.add_method(sel!(presentationAnchorForAuthorizationController:), anchor as extern "C-unwind" fn(_, _, _) -> _);
    }
    b.register()
}

/// Shows the system's Sign in with Apple sheet for a request carrying `nonce_sha256`.
/// Main thread only. False when it can't open (the result then never comes).
pub fn present(nonce_sha256: &str) -> bool {
    if let Ok(mut s) = RESULT.lock() { *s = None }
    let (Some(provider_cls), Some(controller_cls)) = (AnyClass::get(c"ASAuthorizationAppleIDProvider"), AnyClass::get(c"ASAuthorizationController")) else { return false };
    unsafe {
        let provider: *mut AnyObject = msg_send![provider_cls, new];
        let Some(provider) = Retained::from_raw(provider) else { return false };
        let request: *mut AnyObject = msg_send![&*provider, createRequest];
        if request.is_null() { return false }
        let scopes = NSArray::from_slice(&[ASAuthorizationScopeFullName, ASAuthorizationScopeEmail]);
        let _: () = msg_send![request, setRequestedScopes: &*scopes];
        let _: () = msg_send![request, setNonce: &*NSString::from_str(nonce_sha256)];
        let requests = NSArray::from_slice(&[&*request]);
        let controller: *mut AnyObject = msg_send![controller_cls, alloc];
        let controller: *mut AnyObject = msg_send![controller, initWithAuthorizationRequests: &*requests];
        let Some(controller) = Retained::from_raw(controller) else { return false };
        let d: *mut AnyObject = msg_send![delegate_class(), new];
        let Some(d) = Retained::from_raw(d) else { return false };
        let _: () = msg_send![&*controller, setDelegate: &*d];
        let _: () = msg_send![&*controller, setPresentationContextProvider: &*d];
        let _: () = msg_send![&*controller, performRequests];
        SHEET.with_borrow_mut(|s| *s = Some((controller, d)));
    }
    true
}
