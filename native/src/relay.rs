//! Loads a page or a theme for the engine and hands it over with corrected headers. Uses the engine's own
//! network stack, so cookies, proxy and certificates are the same as without us.
use crate::csp;
use crate::engine::{s, ui};
use cef::*;
use std::sync::{Arc, Mutex};

#[derive(Default)]
struct Got {
    started: Option<Urlrequest>,
    waiting: Option<Callback>,
    status: i32,
    failed: Errorcode,
    mime: String,
    headers: Vec<(String, String)>,
    /// where we ended up after redirects, if it's somewhere else
    moved: Option<String>,
    body: Vec<u8>,
    at: usize,
}

wrap_urlrequest_client! {
    struct Loading {
        got: Arc<Mutex<Got>>,
        page: bool,
    }

    impl UrlrequestClient {
        fn on_download_data(&self, _request: Option<&mut Urlrequest>, data: *const u8, data_length: usize) {
            if !data.is_null() {
                // SAFETY: the engine gives us data_length readable bytes for the length of this call
                self.got.lock().unwrap().body.extend_from_slice(unsafe { std::slice::from_raw_parts(data, data_length) });
            }
        }

        fn on_request_complete(&self, request: Option<&mut Urlrequest>) {
            let mut got = self.got.lock().unwrap();
            if let Some(r) = request {
                got.failed = r.request_error();
                if let Some(resp) = r.response() {
                    got.status = resp.status();
                    got.mime = CefString::from(&resp.mime_type()).to_string();
                    let mut map = CefStringMultimap::new();
                    resp.header_map(Some(&mut map));
                    // the body arrives here unpacked, and its cookies are stored already
                    let skip = ["content-encoding", "content-length", "transfer-encoding", "set-cookie"];
                    got.headers = map.into_iter().flat_map(|(k, vs)| vs.into_iter().map(move |v| (k.clone(), v)))
                        .filter(|(k, _)| !skip.iter().any(|n| k.eq_ignore_ascii_case(n))).collect();
                    let asked = r.request().map(|q| CefString::from(&q.url()).to_string());
                    let end = CefString::from(&resp.url()).to_string();
                    got.moved = asked.filter(|a| !end.is_empty() && *a != end).map(|_| end);
                }
            }
            if self.page {
                csp::patch_headers(&mut got.headers);
            } else {
                got.mime = "text/css".into();
                got.headers.retain(|(k, _)| !k.eq_ignore_ascii_case("content-type"));
            }
            got.started = None;
            let waiting = got.waiting.take();
            drop(got);
            if let Some(c) = waiting {
                c.cont();
            }
        }

        fn auth_credentials(&self, _is_proxy: i32, _host: Option<&CefString>, _port: i32, _realm: Option<&CefString>, _scheme: Option<&CefString>, _callback: Option<&mut AuthCallback>) -> i32 {
            0
        }
    }
}

wrap_resource_handler! {
    struct Relay {
        got: Arc<Mutex<Got>>,
        page: bool,
    }

    impl ResourceHandler {
        fn open(&self, request: Option<&mut Request>, handle_request: Option<&mut i32>, callback: Option<&mut Callback>) -> i32 {
            let (Some(r), Some(copy)) = (request, request_create()) else { return 0 };
            copy.set_url(Some(&CefString::from(&r.url())));
            copy.set_method(Some(&s("GET")));
            let mut map = CefStringMultimap::new();
            r.header_map(Some(&mut map));
            copy.set_header_map(Some(&mut map));
            const STORED_CREDENTIALS: i32 = 1 << 3;
            copy.set_flags(if self.page { STORED_CREDENTIALS } else { 0 });
            copy.set_first_party_for_cookies(Some(&CefString::from(&r.first_party_for_cookies())));
            self.got.lock().unwrap().waiting = callback.cloned();
            if let Some(h) = handle_request {
                *h = 0; // we call back
            }
            let (got, page) = (self.got.clone(), self.page);
            ui(move || {
                let mut copy = copy;
                let started = urlrequest_create(Some(&mut copy), Some(&mut Loading::new(got.clone(), page)), None);
                let mut g = got.lock().unwrap();
                if started.is_none() && let Some(c) = g.waiting.take() {
                    c.cancel();
                }
                if g.waiting.is_some() {
                    g.started = started;
                }
            });
            1
        }

        fn response_headers(&self, response: Option<&mut Response>, response_length: Option<&mut i64>, redirect_url: Option<&mut CefString>) {
            let got = self.got.lock().unwrap();
            let Some(r) = response else { return };
            if got.status == 0 {
                r.set_error(got.failed);
                return;
            }
            if let (Some(to), Some(out)) = (&got.moved, redirect_url) {
                out.try_set(to);
                return;
            }
            r.set_status(got.status);
            r.set_mime_type(Some(&s(&got.mime)));
            let mut map = CefStringMultimap::new();
            got.headers.iter().for_each(|(k, v)| _ = map.append(k, v));
            r.set_header_map(Some(&mut map));
            if let Some(l) = response_length {
                *l = got.body.len() as i64;
            }
        }

        fn read(&self, data_out: *mut u8, bytes_to_read: i32, bytes_read: Option<&mut i32>, _callback: Option<&mut ResourceReadCallback>) -> i32 {
            let mut got = self.got.lock().unwrap();
            let n = (got.body.len() - got.at).min(bytes_to_read.max(0) as usize);
            // SAFETY: the engine promises room for bytes_to_read bytes at data_out
            unsafe { std::ptr::copy_nonoverlapping(got.body[got.at..].as_ptr(), data_out, n) };
            got.at += n;
            if let Some(b) = bytes_read {
                *b = n as i32;
            }
            i32::from(n > 0)
        }

        fn cancel(&self) {
            let started = self.got.lock().unwrap().started.take();
            if let Some(r) = started {
                ui(move || r.cancel());
            }
        }
    }
}

pub fn page() -> ResourceHandler {
    Relay::new(Arc::default(), true)
}
pub fn css() -> ResourceHandler {
    Relay::new(Arc::default(), false)
}
