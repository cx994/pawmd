//! [`Http`] in a Web Worker: a synchronous XMLHttpRequest, which a worker
//! may make (a page may not), so the engine's blocking calls stay as they
//! are. Requests go to the page's own origin, so the browser adds the session
//! cookie; `Quiet-Device` says which browser this is (a web session has no
//! device of its own), so the live feed doesn't echo its own commits.

use fdl_core::remote::{Error, Http, Request, Response, Result};
use wasm_bindgen::JsCast;
use web_sys::{XmlHttpRequest, XmlHttpRequestResponseType};

pub struct Xhr { pub device: String }

fn js(e: wasm_bindgen::JsValue) -> String { e.as_string().or_else(|| e.dyn_ref::<js_sys::Error>().map(|e| String::from(e.message()))).unwrap_or_else(|| format!("{e:?}")) }

impl Http for Xhr {
    fn send(&self, req: Request) -> Result<Response> {
        let x = XmlHttpRequest::new().map_err(|e| Error::Other(js(e)))?;
        x.open_with_async(&req.method, &req.url, false).map_err(|e| Error::Other(js(e)))?;
        x.set_response_type(XmlHttpRequestResponseType::Arraybuffer);
        x.set_timeout(120_000);
        for (k, v) in &req.headers {
            // Headers the browser sets itself.
            if k.eq_ignore_ascii_case("content-length") || k.eq_ignore_ascii_case("connection") { continue }
            x.set_request_header(k, v).map_err(|e| Error::Other(js(e)))?;
        }
        if !self.device.is_empty() { let _ = x.set_request_header("Quiet-Device", &self.device); }
        let sent = match &req.body { Some(b) => x.send_with_opt_u8_array(Some(b)), None => x.send() };
        // A network error (or the timeout) throws; status 0 is the same without the throw.
        if let Err(e) = sent { return Err(Error::Offline(js(e))) }
        let status = x.status().unwrap_or(0);
        if status == 0 { return Err(Error::Offline(format!("{} {}: no response", req.method, req.url))) }
        let headers = x.get_all_response_headers().unwrap_or_default().lines()
            .filter_map(|l| l.split_once(':')).map(|(k, v)| (k.trim().to_string(), v.trim().to_string())).collect();
        let body = x.response().ok().filter(|b| !b.is_null() && !b.is_undefined()).map(|b| js_sys::Uint8Array::new(&b).to_vec()).unwrap_or_default();
        Ok(Response { status, headers, body })
    }
}
