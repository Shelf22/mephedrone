//! Chromium (CEF): the window, what the page may load and open, and the messages between page and app.
use crate::page::{PageProcess, message};
use crate::store::{self, paths, safe_join};
use crate::{csp, ipc, os, relay, tray};
use cef::*;
use serde_json::{Value as Json, json};
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

const HOSTS: [&str; 3] = ["discord.com", "canary.discord.com", "ptb.discord.com"];
/// These send themes as plain text, which the engine refuses.
const THEME_HOSTS: [&str; 5] = ["raw.githubusercontent.com", "gist.githubusercontent.com", "gitlab.com", "codeberg.org", "raw.codeberg.page"];
const ABOUT_BLANK: &str = "about:blank";
const MIN: (i32, i32) = (940, 500);

pub fn s(t: &str) -> CefString {
    CefString::from(t)
}
/// Text inside a struct the engine gave us to fill in: it takes over and frees it. (An `s()` would arrive empty.)
/// For a `&mut CefString` use `try_set`, for the same reason.
fn given(t: &str) -> CefString {
    // SAFETY: a zeroed string is a valid empty one, and the length is right
    unsafe {
        let mut raw = std::mem::zeroed();
        sys::cef_string_utf8_to_utf16(t.as_ptr().cast(), t.len(), &mut raw);
        CefString::from(raw)
    }
}
fn t(u: &CefStringUserfree) -> String {
    CefString::from(u).to_string()
}
fn some(t: Option<&CefString>) -> String {
    t.map(CefString::to_string).unwrap_or_default()
}

pub fn is_discord(link: &str) -> bool {
    url::Url::parse(link).is_ok_and(|u| u.scheme() == "https" && u.port().is_none() && u.host_str().is_some_and(|h| HOSTS.contains(&h)))
}

fn home_url(link: Option<&str>) -> String {
    let branch = store::app().text("discordBranch");
    let sub = if branch == "canary" || branch == "ptb" { format!("{branch}.") } else { String::new() };
    let path = link.and_then(link_path).unwrap_or_else(|| "/app".into());
    format!("https://{sub}discord.com{path}")
}
/// discord://-/channels/@me -> /channels/@me
fn link_path(link: &str) -> Option<String> {
    let u = url::Url::parse(link).ok().filter(|u| u.scheme() == "discord")?;
    Some(u.path().to_owned()).filter(|p| p.len() > 1 && p.starts_with('/') && !p.starts_with("//"))
}

// ---------- state that lives on the UI thread ----------

#[derive(Clone, Copy, PartialEq, Debug)]
enum Kind {
    Main,
    Popout,
    /// QuickCSS, About, debug pages
    Side,
}

#[derive(Default)]
struct Ui {
    window: Option<Window>,
    browser: Option<Browser>,
    /// pop-outs by Discord's name for them
    popouts: HashMap<String, (Browser, Window)>,
    next_popout: Vec<(String, Rect)>,
    open: usize,
    side: HashMap<&'static str, Window>,
}
thread_local! {
    static UI: RefCell<Ui> = RefCell::default();
    static LOADED: Cell<bool> = const { Cell::new(false) };
    static SAVE_PLANNED: Cell<bool> = const { Cell::new(false) };
    static CRASHES: Cell<Option<Instant>> = const { Cell::new(None) };
}
static QUITTING: AtomicBool = AtomicBool::new(false);
static RESTART: AtomicBool = AtomicBool::new(false);
static FLAGS: OnceLock<Flags> = OnceLock::new();

#[derive(Default)]
struct Flags {
    minimized: bool,
    vanilla: bool,
    devtools: bool,
    link: Option<String>,
}
fn flags() -> &'static Flags {
    FLAGS.get_or_init(Flags::default)
}

fn main_browser() -> Option<Browser> {
    UI.with_borrow(|u| u.browser.clone())
}
fn main_window() -> Option<Window> {
    UI.with_borrow(|u| u.window.clone())
}

type Job = Box<dyn FnOnce() + Send>;
wrap_task! {
    struct UiJob {
        job: Arc<Mutex<Option<Job>>>,
    }
    impl Task {
        fn execute(&self) {
            let job = self.job.lock().unwrap().take();
            if let Some(job) = job {
                job();
            }
        }
    }
}

/// Runs something on the UI thread: at once if we're on it, otherwise soon.
pub fn ui(f: impl FnOnce() + Send + 'static) {
    if currently_on(ThreadId::UI) != 0 {
        f();
    } else {
        post_task(ThreadId::UI, Some(&mut UiJob::new(Arc::new(Mutex::new(Some(Box::new(f)))))));
    }
}
fn ui_in(ms: i64, f: impl FnOnce() + Send + 'static) {
    post_delayed_task(ThreadId::UI, Some(&mut UiJob::new(Arc::new(Mutex::new(Some(Box::new(f)))))), ms);
}

// ---------- talking to the page ----------

fn to_page(kind: String, id: i32, ok: bool, value: Json) {
    ui(move || {
        let Some(frame) = main_browser().and_then(|b| b.main_frame()) else { return };
        if !is_discord(&t(&frame.url())) {
            return;
        }
        if let Some(mut m) = message("page", &[&kind, &value.to_string()], id, ok) {
            frame.send_process_message(ProcessId::RENDERER, Some(&mut m));
        }
    });
}
pub fn emit(kind: &str, value: Json) {
    to_page(kind.into(), 0, true, value);
}
pub fn answer(id: i32, a: Result<Json, String>) {
    let ok = a.is_ok();
    to_page(String::new(), id, ok, a.unwrap_or_else(Json::from));
}

type Waiting = HashMap<String, Box<dyn FnOnce(Result<Json, String>) + Send>>;
static WAITING: Mutex<Option<Waiting>> = Mutex::new(None);

/// Asks the desktop scripts in the page to do something.
pub fn command(name: &str, data: Json) {
    emit("command", json!({ "nonce": "", "message": name, "data": data }));
}
pub fn command_with_answer(name: &str, data: Json, f: impl FnOnce(Result<Json, String>) + Send + 'static) {
    static N: AtomicU32 = AtomicU32::new(1);
    let nonce = N.fetch_add(1, Ordering::Relaxed).to_string();
    WAITING.lock().unwrap().get_or_insert_default().insert(nonce.clone(), Box::new(f));
    emit("command", json!({ "nonce": nonce, "message": name, "data": data }));
}
pub fn command_answered(nonce: &str, a: Result<Json, String>) {
    let f = WAITING.lock().unwrap().as_mut().and_then(|w| w.remove(nonce));
    if let Some(f) = f {
        f(a);
    }
}

// ---------- files the page may load from us ----------

#[derive(Clone)]
enum Body {
    Text(Arc<Vec<u8>>),
    File(PathBuf),
    /// A script: characters outside Latin-1 become \u escapes, so the engine can store it with one byte
    /// per character instead of two. For the client that is 8 MB instead of 17.
    Script(PathBuf),
}

fn one_byte(code: &str) -> Vec<u8> {
    use std::fmt::Write;
    let mut out = String::with_capacity(code.len() + 4096);
    let mut units = [0u16; 2];
    for c in code.chars() {
        if (c as u32) < 256 {
            out.push(c);
        } else {
            c.encode_utf16(&mut units).iter().for_each(|u| _ = write!(out, "\\u{u:04x}"));
        }
    }
    out.into_bytes()
}

wrap_resource_handler! {
    struct Serve {
        body: Option<Body>,
        mime: &'static str,
        data: Arc<OnceLock<Option<Vec<u8>>>>,
        at: Arc<Mutex<usize>>,
    }

    impl ResourceHandler {
        fn open(&self, _request: Option<&mut Request>, handle_request: Option<&mut i32>, _callback: Option<&mut Callback>) -> i32 {
            self.data.get_or_init(|| match self.body.as_ref()? {
                Body::Text(b) => Some(b.to_vec()),
                Body::File(p) => std::fs::read(p).ok(),
                Body::Script(p) => std::fs::read_to_string(p).ok().map(|c| one_byte(&c)),
            });
            if let Some(h) = handle_request {
                *h = 1;
            }
            1
        }

        fn response_headers(&self, response: Option<&mut Response>, response_length: Option<&mut i64>, _redirect_url: Option<&mut CefString>) {
            let data = self.data.get().and_then(Option::as_ref);
            if let Some(r) = response {
                r.set_status(if data.is_some() { 200 } else { 404 });
                r.set_mime_type(Some(&s(self.mime)));
                r.set_charset(Some(&s("utf-8")));
                r.set_header_by_name(Some(&s("Cache-Control")), Some(&s("no-store")), 1);
                r.set_header_by_name(Some(&s("X-Content-Type-Options")), Some(&s("nosniff")), 1);
            }
            if let Some(l) = response_length {
                *l = data.map_or(0, |d| d.len() as i64);
            }
        }

        fn read(&self, data_out: *mut u8, bytes_to_read: i32, bytes_read: Option<&mut i32>, _callback: Option<&mut ResourceReadCallback>) -> i32 {
            let Some(data) = self.data.get().and_then(Option::as_ref) else { return 0 };
            let mut at = self.at.lock().unwrap();
            let n = (data.len() - *at).min(bytes_to_read.max(0) as usize);
            // SAFETY: the engine promises room for bytes_to_read bytes at data_out
            unsafe { std::ptr::copy_nonoverlapping(data[*at..].as_ptr(), data_out, n) };
            *at += n;
            if let Some(b) = bytes_read {
                *b = n as i32;
            }
            i32::from(n > 0)
        }
    }
}

fn serve(body: Option<Body>, mime: &'static str) -> Option<ResourceHandler> {
    Some(Serve::new(body, mime, Arc::default(), Arc::default()))
}

fn mime_of(name: &str) -> &'static str {
    match name.rsplit('.').next().unwrap_or_default() {
        "css" => "text/css",
        "js" => "text/javascript",
        "html" => "text/html",
        "json" | "map" => "application/json",
        "png" => "image/png",
        "webp" => "image/webp",
        "svg" => "image/svg+xml",
        _ => "application/octet-stream",
    }
}

/// https://discord.com/__mephedrone/…: only ever answered here, never sent to Discord.
fn page_file(name: &str) -> Option<ResourceHandler> {
    let res = &paths().res;
    match name {
        "boot.json" => serve(Some(Body::Text(Arc::new(boot().to_string().into_bytes()))), "application/json"),
        "client.js" => serve(Some(Body::Script(res.join("client/renderer.js"))), "text/plain"),
        "client.css" => serve(Some(Body::File(res.join("client/renderer.css"))), "text/plain"),
        "app.js" => serve(Some(Body::Script(res.join("app/renderer.js"))), "text/plain"),
        "app.css" => serve(Some(Body::File(res.join("app/renderer.css"))), "text/plain"),
        _ => serve(None, "text/plain"),
    }
}

fn chrome_version() -> String {
    // Discord gets the plain version, like every Chrome sends it
    format!("{}.0.0.0", cef::sys::CHROME_VERSION_MAJOR)
}

fn languages() -> Vec<String> {
    let dir = paths().res.join("static/dictionaries");
    let mut l: Vec<String> = std::fs::read_dir(dir).into_iter().flatten().flatten()
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|n| n.ends_with(".bdic") && n.is_char_boundary(5))
        .map(|n| n[..5].to_owned()).collect();
    l.sort();
    l.dedup();
    l
}

fn boot() -> Json {
    json!({
        "client": *store::client().lock(),
        "app": *store::app().lock(),
        "version": env!("CARGO_PKG_VERSION"),
        "hash": option_env!("MEPH_HASH").unwrap_or("local"),
        "chrome": chrome_version(),
        "repo": "https://github.com/Shelf22/mephedrone",
        "settingsDir": paths().settings_dir,
        "autostart": os::autostart_on(),
        "gpu": store::app().on("hardwareAcceleration"),
        "languages": languages(),
        "vanilla": flags().vanilla,
    })
}

wrap_scheme_handler_factory! {
    struct OurFiles;

    impl SchemeHandlerFactory {
        fn create(&self, _browser: Option<&mut Browser>, _frame: Option<&mut Frame>, _scheme_name: Option<&CefString>, request: Option<&mut Request>) -> Option<ResourceHandler> {
            let link = request.map(|r| t(&r.url())).unwrap_or_default();
            let u = url::Url::parse(&link).ok()?;
            let path = u.path().trim_start_matches('/');
            let path = url::form_urlencoded::parse(format!("p={}", path.replace('+', "%2B")).as_bytes()).next().map(|p| p.1.into_owned()).unwrap_or_default();
            let file = match (u.scheme(), u.host_str().unwrap_or_default()) {
                ("vencord", _) => path.strip_prefix("themes/").and_then(|n| safe_join(&paths().themes, n)),
                ("equibop", "app") if path == "editor.html" => return serve(Some(Body::Text(Arc::new(include_bytes!("editor.html").to_vec()))), "text/html"),
                ("equibop", "app") if path == "about.html" => {
                    let page = include_str!("about.html").replace("{{VERSION}}", env!("CARGO_PKG_VERSION"));
                    return serve(Some(Body::Text(Arc::new(page.into_bytes()))), "text/html");
                }
                ("equibop", "assets") => tray::asset(&path),
                ("equibop", "static") => safe_join(&paths().res.join("static"), &path),
                _ => None,
            };
            let mime = file.as_ref().map_or("text/plain", |f| if u.host_str() == Some("assets") { "image/png" } else { mime_of(&f.to_string_lossy()) });
            serve(file.map(Body::File), mime)
        }
    }
}

// ---------- requests ----------

/// Discord's tracking. The NoTrack plugin stops it in the page; this also catches what slips past it.
fn is_tracking(u: &url::Url) -> bool {
    let host = u.host_str().unwrap_or_default();
    let path = u.path();
    host.ends_with("sentry.io")
        || (HOSTS.contains(&host)
            && (path.starts_with("/error-reporting-proxy")
                || path.strip_prefix("/api/").is_some_and(|p| {
                    let p = p.split_once('/').filter(|(v, _)| v.starts_with('v')).map_or(p, |x| x.1);
                    p == "science" || p == "metrics" || p.starts_with("metrics/")
                })))
}

wrap_resource_request_handler! {
    struct Requests {
        kind: Kind,
    }

    impl ResourceRequestHandler {
        fn on_before_resource_load(&self, _browser: Option<&mut Browser>, _frame: Option<&mut Frame>, request: Option<&mut Request>, _callback: Option<&mut Callback>) -> ReturnValue {
            let blocked = request.and_then(|r| url::Url::parse(&t(&r.url())).ok()).is_some_and(|u| is_tracking(&u));
            if blocked { ReturnValue::CANCEL } else { ReturnValue::CONTINUE }
        }

        fn resource_handler(&self, _browser: Option<&mut Browser>, frame: Option<&mut Frame>, request: Option<&mut Request>) -> Option<ResourceHandler> {
            let request = request?;
            let u = url::Url::parse(&t(&request.url())).ok().filter(|u| u.scheme() == "https")?;
            let host = u.host_str()?;
            let ours = self.kind == Kind::Main && frame.is_some_and(|f| f.is_main() != 0);
            if ours && THEME_HOSTS.contains(&host) && request.resource_type() == ResourceType::STYLESHEET {
                return Some(relay::css());
            }
            if !HOSTS.contains(&host) {
                return None;
            }
            let Some(name) = u.path().strip_prefix("/__mephedrone/") else {
                let page = ours && !flags().vanilla && request.resource_type() == ResourceType::MAIN_FRAME && t(&request.method()) == "GET";
                return page.then(relay::page);
            };
            if ours { page_file(name) } else { serve(None, "text/plain") }
        }

        fn on_protocol_execution(&self, _browser: Option<&mut Browser>, _frame: Option<&mut Frame>, _request: Option<&mut Request>, allow_os_execution: Option<&mut i32>) {
            if let Some(a) = allow_os_execution {
                *a = 0;
            }
        }
    }
}

wrap_request_handler! {
    struct Navigation {
        kind: Kind,
    }

    impl RequestHandler {
        fn on_before_browse(&self, _browser: Option<&mut Browser>, frame: Option<&mut Frame>, request: Option<&mut Request>, _user_gesture: i32, _is_redirect: i32) -> i32 {
            let main = frame.is_some_and(|f| f.is_main() != 0);
            let link = request.map(|r| t(&r.url())).unwrap_or_default();
            if !main || is_discord(&link) {
                return 0;
            }
            match self.kind {
                // "back" from the first page must not end on the empty start page
                Kind::Main if link == ABOUT_BLANK => return i32::from(LOADED.get()),
                Kind::Popout if link.starts_with("about:") => return 0,
                Kind::Side if link.starts_with("equibop://") || link.starts_with("chrome://") => return 0,
                _ => {}
            }
            os::open_external(&link);
            1
        }

        fn on_open_urlfrom_tab(&self, _browser: Option<&mut Browser>, _frame: Option<&mut Frame>, target_url: Option<&CefString>, _target_disposition: WindowOpenDisposition, _user_gesture: i32) -> i32 {
            os::open_external(&some(target_url));
            1
        }

        fn resource_request_handler(&self, _browser: Option<&mut Browser>, _frame: Option<&mut Frame>, _request: Option<&mut Request>, _is_navigation: i32, _is_download: i32, _request_initiator: Option<&CefString>, _disable_default_handling: Option<&mut i32>) -> Option<ResourceRequestHandler> {
            Some(Requests::new(self.kind))
        }

        fn on_render_process_terminated(&self, browser: Option<&mut Browser>, _status: TerminationStatus, _error_code: i32, error_string: Option<&CefString>) {
            if self.kind != Kind::Main {
                return;
            }
            eprintln!("[page] stopped: {}", some(error_string));
            // once is bad luck; twice within ten seconds would go on forever
            let again = CRASHES.replace(Some(Instant::now())).is_some_and(|w| w.elapsed() < Duration::from_secs(10));
            if let Some(b) = browser.filter(|_| !again) {
                b.reload();
            }
        }
    }
}

// ---------- everything else the engine asks us about ----------

wrap_life_span_handler! {
    struct Lives {
        kind: Kind,
    }

    impl LifeSpanHandler {
        fn on_before_popup(&self, _browser: Option<&mut Browser>, _frame: Option<&mut Frame>, _popup_id: i32, target_url: Option<&CefString>, target_frame_name: Option<&CefString>, _target_disposition: WindowOpenDisposition, _user_gesture: i32, popup_features: Option<&PopupFeatures>, _window_info: Option<&mut WindowInfo>, client: Option<&mut Option<Client>>, _settings: Option<&mut BrowserSettings>, extra_info: Option<&mut Option<DictionaryValue>>, _no_javascript_access: Option<&mut i32>) -> i32 {
            let (link, name) = (some(target_url), some(target_frame_name));
            let path = url::Url::parse(&link).map(|u| u.path().to_owned()).unwrap_or_default();
            let popout = self.kind == Kind::Main && name.starts_with("DISCORD_") && path == "/popout" && is_discord(&link);
            if popout && let Some((_, w)) = UI.with_borrow(|u| u.popouts.get(&name).cloned()) {
                w.show();
                w.activate();
                return 1;
            }
            if !popout && !(self.kind == Kind::Main && (link == ABOUT_BLANK || link.is_empty())) {
                // the page that Discord shows for a moment before the real login link of a connection
                if !(name == "authorize" && link.contains("loading=true")) {
                    os::open_external(&link);
                }
                return 1;
            }
            let size = popup_features.map_or(Rect::default(), |f| Rect {
                x: if f.x_set != 0 { f.x } else { 0 },
                y: if f.y_set != 0 { f.y } else { 0 },
                width: if f.width_set != 0 { f.width.max(320) } else { 960 },
                height: if f.height_set != 0 { f.height.max(180) } else { 640 },
            });
            UI.with_borrow_mut(|u| u.next_popout.push((name, size)));
            if let Some(c) = client {
                *c = Some(App_::client(Kind::Popout));
            }
            if let Some(e) = extra_info {
                *e = None; // no bridge in there
            }
            0
        }

        fn on_after_created(&self, browser: Option<&mut Browser>) {
            UI.with_borrow_mut(|u| u.open += 1);
            let Some(b) = browser.filter(|_| self.kind == Kind::Main) else { return };
            UI.with_borrow_mut(|u| u.browser = Some(b.clone()));
            apply_preferences();
            ui_in(0, || {
                if let Some(f) = main_browser().and_then(|b| b.main_frame()) {
                    f.load_url(Some(&s(&home_url(flags().link.as_deref()))));
                }
            });
        }

        fn on_before_close(&self, browser: Option<&mut Browser>) {
            let id = browser.map(|b| b.identifier());
            let last = UI.with_borrow_mut(|u| {
                u.popouts.retain(|_, (b, _)| Some(b.identifier()) != id);
                if self.kind == Kind::Main {
                    u.browser = None;
                }
                u.open = u.open.saturating_sub(1);
                u.open == 0
            });
            if last {
                quit_message_loop();
            }
        }
    }
}

wrap_load_handler! {
    struct Loads {
        kind: Kind,
    }

    impl LoadHandler {
        fn on_load_end(&self, _browser: Option<&mut Browser>, frame: Option<&mut Frame>, _http_status_code: i32) {
            if self.kind == Kind::Main && frame.is_some_and(|f| f.is_main() != 0 && is_discord(&t(&f.url()))) {
                LOADED.set(true);
            }
        }

        fn on_load_error(&self, browser: Option<&mut Browser>, frame: Option<&mut Frame>, error_code: Errorcode, error_text: Option<&CefString>, failed_url: Option<&CefString>) {
            let main = self.kind == Kind::Main && frame.is_some_and(|f| f.is_main() != 0);
            if !main || error_code == Errorcode::ABORTED {
                return;
            }
            let link = some(failed_url);
            eprintln!("[page] {link}: {}", some(error_text));
            if let Some(w) = browser.and_then(|b| window_of(b)) {
                w.set_title(Some(&s("[MEPHEDRONE]: no connection, trying again…")));
            }
            ui_in(3000, move || {
                if let Some(f) = main_browser().and_then(|b| b.main_frame()) {
                    f.load_url(Some(&s(&link)));
                }
            });
        }
    }
}

const MIC_CAMERA_SCREEN: u32 = 1 | 2 | 8;
/// clipboard, storage, idle detection, notifications, keyboard/pointer lock, multiple downloads, window placement
const HARMLESS: u32 = 16 | 32 | 64 | 2048 | 16384 | 32768 | 65536 | 131_072 | 1_048_576 | 8_388_608;

wrap_permission_handler! {
    struct Permissions;

    impl PermissionHandler {
        fn on_request_media_access_permission(&self, browser: Option<&mut Browser>, _frame: Option<&mut Frame>, requesting_origin: Option<&CefString>, requested_permissions: u32, callback: Option<&mut MediaAccessCallback>) -> i32 {
            // both the window and whoever asks have to be Discord: embeds (YouTube, activities) get nothing
            let top = browser.and_then(|b| b.main_frame()).map(|f| t(&f.url())).unwrap_or_default();
            let ok = is_discord(&some(requesting_origin)) && is_discord(&top) && requested_permissions & !MIC_CAMERA_SCREEN == 0;
            if let Some(c) = callback {
                if ok { c.cont(requested_permissions) } else { c.cancel() }
            }
            1
        }

        fn on_show_permission_prompt(&self, _browser: Option<&mut Browser>, _prompt_id: u64, requesting_origin: Option<&CefString>, requested_permissions: u32, callback: Option<&mut PermissionPromptCallback>) -> i32 {
            // the real location is never on the list
            let ok = is_discord(&some(requesting_origin)) && requested_permissions & !HARMLESS == 0;
            if let Some(c) = callback {
                c.cont(if ok { PermissionRequestResult::ACCEPT } else { PermissionRequestResult::DENY });
            }
            1
        }
    }
}

wrap_context_menu_handler! {
    struct Menus {
        kind: Kind,
    }

    impl ContextMenuHandler {
        fn on_before_context_menu(&self, _browser: Option<&mut Browser>, _frame: Option<&mut Frame>, params: Option<&mut ContextMenuParams>, model: Option<&mut MenuModel>) {
            if self.kind != Kind::Main {
                return;
            }
            // Discord draws its own menu; tell it which word is misspelled and what it could be
            if let Some(p) = params {
                let mut ideas = CefStringList::new();
                p.dictionary_suggestions(Some(&mut ideas));
                emit("spell", json!([t(&p.misspelled_word()), ideas.into_iter().collect::<Vec<_>>()]));
            }
            if let Some(m) = model {
                m.clear();
            }
        }
    }
}

wrap_keyboard_handler! {
    struct Keys {
        kind: Kind,
    }

    impl KeyboardHandler {
        fn on_pre_key_event(&self, browser: Option<&mut Browser>, event: Option<&KeyEvent>, _os_event: Option<&mut sys::XEvent>, _is_keyboard_shortcut: Option<&mut i32>) -> i32 {
            let (Some(b), Some(e)) = (browser, event) else { return 0 };
            if e.type_ != KeyEventType::RAWKEYDOWN {
                return 0;
            }
            let (shift, ctrl, alt) = (e.modifiers & 2 != 0, e.modifiers & 4 != 0, e.modifiers & 8 != 0);
            let zoom = |by: Option<f64>| {
                if let Some(h) = b.host() {
                    h.set_zoom_level(by.map_or(0.0, |d| (h.zoom_level() + d).clamp(-6.0, 6.0)));
                }
            };
            match (e.windows_key_code, ctrl, shift, alt) {
                (187 | 107, true, _, false) => zoom(Some(0.5)),
                (189 | 109, true, _, false) => zoom(Some(-0.5)),
                (48 | 96, true, false, false) => zoom(None),
                (82, true, _, false) if self.kind == Kind::Main => b.reload(),
                (81, true, false, false) if self.kind == Kind::Main => quit(false),
                (87, true, false, false) if self.kind != Kind::Main => _ = window_of(b).map(|w| w.close()),
                (122, false, false, false) => _ = window_of(b).map(|w| w.set_fullscreen(i32::from(w.is_fullscreen() == 0))),
                (73, true, true, false) | (123, false, false, false) if flags().devtools => {
                    if let Some(h) = b.host() {
                        h.show_dev_tools(None, None, None, None);
                    }
                }
                _ => return 0,
            }
            1
        }
    }
}

wrap_display_handler! {
    struct Titles {
        kind: Kind,
    }

    impl DisplayHandler {
        fn on_title_change(&self, browser: Option<&mut Browser>, title: Option<&CefString>) {
            let Some(w) = browser.and_then(|b| window_of(b)) else { return };
            let title = some(title);
            if self.kind == Kind::Main && (store::app().on("staticTitle") || title.is_empty() || title == ABOUT_BLANK) {
                return w.set_title(Some(&s("[MEPHEDRONE]")));
            }
            w.set_title(Some(&s(&title)));
        }

        fn on_fullscreen_mode_change(&self, browser: Option<&mut Browser>, fullscreen: i32) {
            if let Some(w) = browser.and_then(|b| window_of(b)) {
                w.set_fullscreen(fullscreen);
            }
        }
    }
}

wrap_download_handler! {
    struct Downloads;

    impl DownloadHandler {
        // the library's own answer is "no"
        fn can_download(&self, _browser: Option<&mut Browser>, _url: Option<&CefString>, _request_method: Option<&CefString>) -> i32 { 1 }

        fn on_before_download(&self, _browser: Option<&mut Browser>, _download_item: Option<&mut DownloadItem>, suggested_name: Option<&CefString>, callback: Option<&mut BeforeDownloadCallback>) -> i32 {
            let name = some(suggested_name);
            let name = name.rsplit('/').next().filter(|n| !n.is_empty()).unwrap_or("download");
            let dir = std::process::Command::new("xdg-user-dir").arg("DOWNLOAD").output().ok()
                .and_then(|o| String::from_utf8(o.stdout).ok()).map(|p| PathBuf::from(p.trim_end()))
                .filter(|p| p.is_dir()).unwrap_or_else(std::env::temp_dir);
            if let Some(c) = callback {
                c.cont(Some(&s(&dir.join(name).to_string_lossy())), 1);
            }
            1
        }
    }
}

wrap_drag_handler! {
    struct TitleBar;

    impl DragHandler {
        // without the system's title bar, the page says which parts move the window
        fn on_draggable_regions_changed(&self, browser: Option<&mut Browser>, frame: Option<&mut Frame>, regions: Option<&[DraggableRegion]>) {
            if frame.is_some_and(|f| f.is_main() != 0)
                && let Some(w) = browser.and_then(|b| window_of(b))
            {
                w.set_draggable_regions(regions);
            }
        }
    }
}

wrap_client! {
    struct PageClient {
        kind: Kind,
    }

    impl Client {
        fn life_span_handler(&self) -> Option<LifeSpanHandler> { Some(Lives::new(self.kind)) }
        fn request_handler(&self) -> Option<RequestHandler> { Some(Navigation::new(self.kind)) }
        fn load_handler(&self) -> Option<LoadHandler> { Some(Loads::new(self.kind)) }
        fn permission_handler(&self) -> Option<PermissionHandler> { Some(Permissions::new()) }
        fn context_menu_handler(&self) -> Option<ContextMenuHandler> { Some(Menus::new(self.kind)) }
        fn keyboard_handler(&self) -> Option<KeyboardHandler> { Some(Keys::new(self.kind)) }
        fn display_handler(&self) -> Option<DisplayHandler> { Some(Titles::new(self.kind)) }
        fn download_handler(&self) -> Option<DownloadHandler> { Some(Downloads::new()) }
        fn drag_handler(&self) -> Option<DragHandler> { Some(TitleBar::new()) }

        fn on_process_message_received(&self, browser: Option<&mut Browser>, frame: Option<&mut Frame>, _source_process: ProcessId, message: Option<&mut ProcessMessage>) -> i32 {
            let (Some(b), Some(frame), Some(a)) = (browser, frame, message.and_then(|m| m.argument_list())) else { return 0 };
            let (id, channel) = (a.int(0), t(&a.string(1)));
            let link = t(&frame.url());
            if frame.is_main() == 0 {
                return 0;
            }
            let args = serde_json::from_str(&t(&a.string(2))).unwrap_or(Json::Null);
            if self.kind == Kind::Main && is_discord(&link) {
                ipc::handle(&channel, &args, ipc::Reply(id));
            } else if self.kind == Kind::Side && link.starts_with("equibop://app/") && (channel == "css.get" || channel == "css.set") {
                let value = if channel == "css.get" {
                    Json::from(std::fs::read_to_string(&paths().quick_css).unwrap_or_default())
                } else {
                    let _ = store::write_safely(&paths().quick_css, args[0].as_str().unwrap_or_default().as_bytes());
                    Json::Null
                };
                if let (Some(f), Some(mut m)) = (b.main_frame(), crate::page::message("page", &["", &value.to_string()], id, true)) {
                    f.send_process_message(ProcessId::RENDERER, Some(&mut m));
                }
            }
            1
        }
    }
}

// ---------- windows ----------

fn window_of(b: &mut Browser) -> Option<Window> {
    browser_view_get_for_browser(Some(b))?.window()
}

fn icon() -> Option<Image> {
    let png = std::fs::read(paths().res.join("static/icon.png")).ok()?;
    let i = image_create()?;
    (i.add_png(1.0, Some(&png)) != 0).then_some(i)
}

/// "rgb(1, 2, 3)" or "#010203" as the engine wants it
fn colour(text: &str) -> Option<u32> {
    let n: Vec<u32> = match text.strip_prefix('#') {
        Some(h) if h.len() == 6 => (0..3).map(|i| u32::from_str_radix(h.get(i * 2..i * 2 + 2)?, 16).ok()).collect::<Option<_>>()?,
        _ => text.split(|c: char| !c.is_ascii_digit() && c != '.').filter_map(|p| p.parse::<f32>().ok()).map(|f| f as u32).collect(),
    };
    (n.len() >= 3 && n[..3].iter().all(|v| *v < 256)).then(|| 0xff00_0000 | n[0] << 16 | n[1] << 8 | n[2])
}

wrap_window_delegate! {
    struct WindowRules {
        kind: Kind,
        name: String,
        bounds: Rect,
        view: RefCell<Option<BrowserView>>,
    }

    impl ViewDelegate {
        fn minimum_size(&self, _view: Option<&mut View>) -> Size {
            let (width, height) = match self.kind {
                Kind::Main if !store::app().on("disableMinSize") => MIN,
                _ => (320, 180),
            };
            Size { width, height }
        }
    }

    impl PanelDelegate {}

    impl WindowDelegate {
        fn on_window_created(&self, window: Option<&mut Window>) {
            let (Some(w), Some(v)) = (window, self.view.borrow().clone()) else { return };
            w.set_background_color(background());
            w.set_title(Some(&s("[MEPHEDRONE]")));
            if let Some(mut i) = icon() {
                w.set_window_icon(Some(&mut i));
                w.set_window_app_icon(Some(&mut i));
            }
            w.add_child_view(Some(&mut View::from(&v)));
            match self.kind {
                Kind::Main => UI.with_borrow_mut(|u| u.window = Some(w.clone())),
                Kind::Popout => if let Some(b) = v.browser() {
                    UI.with_borrow_mut(|u| _ = u.popouts.insert(self.name.clone(), (b, w.clone())));
                }
                Kind::Side => {}
            }
            if self.kind != Kind::Main || !flags().minimized {
                w.show();
                v.request_focus();
            }
        }

        fn on_window_destroyed(&self, _window: Option<&mut Window>) {
            self.view.replace(None);
            match self.kind {
                Kind::Main => UI.with_borrow_mut(|u| u.window = None),
                Kind::Side => UI.with_borrow_mut(|u| u.side.retain(|_, w| w.is_closed() == 0)),
                Kind::Popout => {}
            }
        }

        fn on_window_activation_changed(&self, window: Option<&mut Window>, active: i32) {
            if active != 0 && self.kind == Kind::Main && let Some(w) = window {
                blink(w, false);
            }
        }

        fn on_window_bounds_changed(&self, _window: Option<&mut Window>, _new_bounds: Option<&Rect>) {
            // comes many times a second while dragging
            if self.kind == Kind::Main && !SAVE_PLANNED.replace(true) {
                ui_in(700, || {
                    SAVE_PLANNED.set(false);
                    save_bounds();
                });
            }
        }

        fn can_close(&self, window: Option<&mut Window>) -> i32 {
            let Some(b) = self.view.borrow().as_ref().and_then(|v| v.browser()) else { return 1 };
            if self.kind == Kind::Main && !QUITTING.load(Ordering::Relaxed) {
                save_bounds();
                if store::app().on("minimizeToTray") && tray::there() {
                    if let Some(w) = window {
                        w.hide();
                    }
                    return 0;
                }
                QUITTING.store(true, Ordering::Relaxed);
                close_others();
            }
            b.host().map_or(1, |h| h.try_close_browser())
        }

        // the library's own answer to these three is "no", and then fullscreen doesn't work either
        fn can_resize(&self, _window: Option<&mut Window>) -> i32 { 1 }
        fn can_maximize(&self, _window: Option<&mut Window>) -> i32 { 1 }
        fn can_minimize(&self, _window: Option<&mut Window>) -> i32 { 1 }

        fn initial_bounds(&self, _window: Option<&mut Window>) -> Rect { self.bounds.clone() }

        fn initial_show_state(&self, _window: Option<&mut Window>) -> ShowState {
            if self.kind == Kind::Main && store::state().on("maximized") { ShowState::MAXIMIZED } else { ShowState::NORMAL }
        }

        fn is_frameless(&self, _window: Option<&mut Window>) -> i32 {
            i32::from(self.kind != Kind::Side && !store::app().on("nativeTitleBar"))
        }

        fn window_runtime_style(&self) -> RuntimeStyle { RuntimeStyle::ALLOY }

        fn linux_window_properties(&self, _window: Option<&mut Window>, properties: Option<&mut LinuxWindowProperties>) -> i32 {
            if let Some(p) = properties {
                p.wayland_app_id = given("mephedrone");
                p.wm_class_class = given("mephedrone");
                p.wm_class_name = given("mephedrone");
            }
            1
        }
    }
}

wrap_browser_view_delegate! {
    struct ViewRules {
        style: RuntimeStyle, // (the macro wants at least one field)
    }

    impl ViewDelegate {}

    impl BrowserViewDelegate {
        fn on_popup_browser_view_created(&self, _browser_view: Option<&mut BrowserView>, popup_browser_view: Option<&mut BrowserView>, is_devtools: i32) -> i32 {
            let (kind, name, bounds) = if is_devtools != 0 {
                (Kind::Side, String::new(), Rect { x: 0, y: 0, width: 1100, height: 700 })
            } else {
                let (n, b) = UI.with_borrow_mut(|u| u.next_popout.pop()).unwrap_or_default();
                (Kind::Popout, n, b)
            };
            window_create_top_level(Some(&mut WindowRules::new(kind, name, bounds, RefCell::new(popup_browser_view.cloned()))));
            1
        }

        fn delegate_for_popup_browser_view(&self, _browser_view: Option<&mut BrowserView>, _settings: Option<&BrowserSettings>, _client: Option<&mut Client>, _is_devtools: i32) -> Option<BrowserViewDelegate> {
            Some(ViewRules::new(RuntimeStyle::ALLOY))
        }

        fn browser_runtime_style(&self) -> RuntimeStyle { self.style }
    }
}

fn background() -> u32 {
    let app = store::app();
    app.on("splashTheming").then(|| colour(&app.text("splashBackground"))).flatten().unwrap_or(0xff31_3338)
}

fn open_window(kind: Kind, link: &str, bridge: &str, bounds: Rect) -> Option<Window> {
    let info = dictionary_value_create();
    if let Some(i) = &info {
        i.set_string(Some(&s("mephedrone")), Some(&s(bridge)));
    }
    let settings = BrowserSettings { background_color: background(), ..Default::default() };
    let view = browser_view_create(Some(&mut App_::client(kind)), Some(&s(link)), Some(&settings), info.as_ref().cloned().as_mut(), None, Some(&mut ViewRules::new(RuntimeStyle::ALLOY)));
    window_create_top_level(Some(&mut WindowRules::new(kind, String::new(), bounds, RefCell::new(view))))
}

fn save_bounds() {
    let Some(w) = main_window().filter(|w| w.is_minimized() == 0 && w.is_visible() != 0 && w.is_fullscreen() == 0) else { return };
    let (max, b) = (w.is_maximized() != 0, w.bounds());
    let state = store::state();
    if let Some(o) = state.lock().as_object_mut() {
        o.insert("maximized".into(), max.into());
        if !max {
            o.insert("windowBounds".into(), json!({ "x": b.x, "y": b.y, "width": b.width, "height": b.height }));
        }
    }
    state.save();
}

fn saved_bounds() -> Rect {
    let b = store::state().get("windowBounds");
    let n = |k: &str| b[k].as_i64().map(|v| v as i32);
    let (width, height) = (n("width").unwrap_or(1280).max(320), n("height").unwrap_or(720).max(180));
    let r = Rect { x: n("x").unwrap_or(0), y: n("y").unwrap_or(0), width, height };
    // a monitor may be gone since last time
    let mut displays = vec![None; display_get_count()];
    display_get_alls(Some(&mut displays));
    let seen = displays.iter().flatten().any(|d| {
        let d = d.bounds();
        r.x < d.x + d.width - 40 && r.x + r.width > d.x + 40 && r.y >= d.y - 20 && r.y < d.y + d.height - 40
    });
    if seen { r } else { Rect { x: 0, y: 0, ..r } }
}

pub fn show_main(toggle: bool) {
    let Some(w) = main_window() else { return };
    if toggle && w.is_visible() != 0 && w.is_minimized() == 0 && w.is_active() != 0 {
        return w.hide();
    }
    if w.is_minimized() != 0 {
        w.restore();
    }
    w.show();
    w.activate();
}

pub fn window_action(what: &str, popout: Option<&str>) {
    let w = match popout {
        Some(name) => UI.with_borrow(|u| u.popouts.get(name).map(|p| p.1.clone())),
        None => main_window(),
    };
    let Some(w) = w else { return };
    match what {
        "close" => w.close(),
        "minimize" => w.minimize(),
        _ if w.is_maximized() != 0 => w.restore(),
        _ => w.maximize(),
    }
}

fn blink(w: &Window, on: bool) {
    static BLINKING: AtomicBool = AtomicBool::new(false);
    if BLINKING.swap(on, Ordering::Relaxed) != on && !crate::share::wayland() {
        let id = w.window_handle() as u32;
        std::thread::spawn(move || crate::share::attention(id, on));
    }
}
pub fn flash(on: bool) {
    if let Some(w) = main_window().filter(|w| !on || w.is_active() == 0) {
        blink(&w, on);
    }
}

fn close_others() {
    let others: Vec<Window> = UI.with_borrow(|u| u.popouts.values().map(|p| p.1.clone()).chain(u.side.values().cloned()).collect());
    others.iter().for_each(|w| w.close());
}

pub fn quit(restart: bool) {
    RESTART.store(restart, Ordering::Relaxed);
    save_bounds();
    QUITTING.store(true, Ordering::Relaxed);
    close_others();
    match main_window() {
        Some(w) => w.close(),
        None => quit_message_loop(),
    }
}

fn side_window(name: &'static str, link: &str, bridge: &str, size: (i32, i32)) {
    if let Some(w) = UI.with_borrow(|u| u.side.get(name).cloned()).filter(|w| w.is_closed() == 0) {
        w.show();
        return w.activate();
    }
    if let Some(w) = open_window(Kind::Side, link, bridge, Rect { x: 0, y: 0, width: size.0, height: size.1 }) {
        UI.with_borrow_mut(|u| _ = u.side.insert(name, w));
    }
}
pub fn open_css_editor() {
    side_window("css", "equibop://app/editor.html", "editor", (900, 640));
}
pub fn open_about() {
    side_window("about", "equibop://app/about.html", "", (560, 480));
}
pub fn open_debug(page: &str) {
    match page {
        "gpu" => side_window("gpu", "chrome://gpu", "", (1000, 700)),
        "webrtc-internals" => side_window("webrtc", "chrome://webrtc-internals", "", (1000, 700)),
        _ => {}
    }
}

pub fn spell_replace(word: &str) {
    if let Some(h) = main_browser().and_then(|b| b.host()) {
        h.replace_misspelling(Some(&s(word)));
    }
}
pub fn spell_add(word: &str) {
    if let Some(h) = main_browser().and_then(|b| b.host()) {
        h.add_word_to_dictionary(Some(&s(word)));
    }
}

type Chosen = Box<dyn FnOnce(Option<PathBuf>) + Send>;
wrap_run_file_dialog_callback! {
    struct Picked {
        f: Arc<Mutex<Option<Chosen>>>,
    }
    impl RunFileDialogCallback {
        fn on_file_dialog_dismissed(&self, file_paths: Option<&mut CefStringList>) {
            let first = file_paths.and_then(|l| std::mem::take(l).into_iter().next()).map(PathBuf::from);
            let f = self.f.lock().unwrap().take();
            if let Some(f) = f {
                f(first);
            }
        }
    }
}
pub fn choose_picture(title: &str, f: impl FnOnce(Option<PathBuf>) + Send + 'static) {
    let Some(h) = main_browser().and_then(|b| b.host()) else { return f(None) };
    let mut types = CefStringList::new();
    types.append("image/*");
    h.run_file_dialog(FileDialogMode::OPEN, Some(&s(title)), None, Some(&mut types), Some(&mut Picked::new(Arc::new(Mutex::new(Some(Box::new(f)))))));
}

// ---------- start ----------

fn set_pref(name: &str, fill: impl FnOnce(&Value)) {
    let ctx = main_browser().and_then(|b| b.host()).and_then(|h| h.request_context());
    let (Some(ctx), Some(mut v)) = (ctx, value_create()) else { return };
    fill(&v);
    let mut error = s(" "); // (an empty default would arrive as a null pointer and be refused)
    if ctx.set_preference(Some(&s(name)), Some(&mut v), Some(&mut error)) == 0 {
        eprintln!("[settings] {name}: {error} (known: {}, changeable: {})", ctx.has_preference(Some(&s(name))), ctx.can_set_preference(Some(&s(name))));
    }
}

pub fn apply_preferences() {
    let policy = store::app().text("webRTCIPHandlingPolicy");
    set_pref("webrtc.ip_handling_policy", |v| _ = v.set_string(Some(&s(if policy.is_empty() { "default" } else { &policy }))));
    // only languages whose dictionary ships with the app: Chromium would fetch any other from Google
    let have = languages();
    let mut want: Vec<String> = store::app().get("spellCheckLanguages").as_array().into_iter().flatten().filter_map(Json::as_str)
        .chain(["en-US"]).filter(|l| have.iter().any(|h| h == l)).map(String::from).collect();
    want.dedup();
    want.truncate(5);
    set_pref("spellcheck.dictionaries", |v| {
        if let Some(mut l) = list_value_create() {
            want.iter().enumerate().for_each(|(i, w)| _ = l.set_string(i, Some(&s(w))));
            v.set_list(Some(&mut l));
        }
    });
    set_pref("browser.enable_spellchecking", |v| _ = v.set_bool(1));
}

/// Chromium looks for dictionaries here and downloads what is missing: so nothing may be missing.
fn copy_dictionaries() {
    let to = paths().profile.join("Dictionaries");
    let _ = std::fs::create_dir_all(&to);
    for e in std::fs::read_dir(paths().res.join("static/dictionaries")).into_iter().flatten().flatten() {
        let target = to.join(e.file_name());
        if e.path().extension().is_some_and(|x| x == "bdic") && !target.exists() {
            let _ = std::fs::copy(e.path(), target);
        }
    }
}

/// Tells the page when quickCss.css or a theme changes on disk.
fn watch_files() {
    std::thread::spawn(|| {
        let time = |p: &std::path::Path| std::fs::metadata(p).and_then(|m| m.modified()).ok();
        let themes = || -> HashSet<_> {
            std::fs::read_dir(&paths().themes).into_iter().flatten().flatten().map(|e| (e.file_name(), time(&e.path()))).collect()
        };
        let (mut css, mut all) = (time(&paths().quick_css), themes());
        loop {
            std::thread::sleep(Duration::from_secs(1));
            let (c, a) = (time(&paths().quick_css), themes());
            if c != css {
                css = c;
                emit("css", std::fs::read_to_string(&paths().quick_css).unwrap_or_default().into());
            }
            if a != all {
                all = a;
                emit("themes", Json::Null);
            }
        }
    });
}

fn outside_command(cmd: Json, reply: Box<dyn FnOnce(String) + Send>) {
    let ask = |name: &str, reply: Box<dyn FnOnce(String) + Send>| {
        command_with_answer(name, Json::Null, move |a| reply(a.ok().and_then(|v| v.as_str().map(String::from)).unwrap_or_else(|| "Not in call".into())));
    };
    match cmd["cmd"].as_str().unwrap_or_default() {
        "open" => {
            if let Some(p) = cmd["link"].as_str().and_then(link_path) {
                command("navigate", p.into());
            }
            ui(|| show_main(false));
        }
        "toggle-mic" => emit("voice.mute", Json::Null),
        "toggle-deafen" => emit("voice.deaf", Json::Null),
        "toggle-vad" => emit("voice.vad", Json::Null),
        "is-in-call" => return ask("query:isInCall", reply),
        "get-voice-channel-name" => return ask("query:voiceChannelName", reply),
        "get-call-duration" => return ask("query:callDuration", reply),
        _ => {}
    }
    reply("ok".into());
}

wrap_browser_process_handler! {
    struct Start;

    impl BrowserProcessHandler {
        fn on_context_initialized(&self) {
            for scheme in ["vencord", "equibop"] {
                register_scheme_handler_factory(Some(&s(scheme)), None, Some(&mut OurFiles::new()));
            }
            open_window(Kind::Main, ABOUT_BLANK, "main", saved_bounds());
            watch_files();
            os::listen(outside_command);
            std::thread::spawn(|| {
                if store::app().on("tray") {
                    tray::set(true);
                } else if flags().minimized {
                    ui(|| show_main(false)); // hidden without a tray would mean gone
                }
            });
        }
    }
}

wrap_app! {
    struct App_;

    impl App {
        fn on_register_custom_schemes(&self, registrar: Option<&mut SchemeRegistrar>) {
            let (standard, secure, cors, fetch) = (1, 8, 16, 64);
            if let Some(r) = registrar {
                r.add_custom_scheme(Some(&s("vencord")), secure | cors | fetch);
                r.add_custom_scheme(Some(&s("equibop")), standard | secure | cors | fetch);
            }
        }

        fn on_before_command_line_processing(&self, process_type: Option<&CefString>, command_line: Option<&mut CommandLine>) {
            if let Some(c) = command_line.filter(|_| some(process_type).is_empty()) {
                switches(c);
            }
        }

        fn browser_process_handler(&self) -> Option<BrowserProcessHandler> { Some(Start::new()) }
        fn render_process_handler(&self) -> Option<RenderProcessHandler> { Some(PageProcess::new()) }
    }
}
impl App_ {
    fn client(kind: Kind) -> Client {
        PageClient::new(kind)
    }
}

fn switches(c: &mut CommandLine) {
    let app = store::app();
    let mut on: Vec<String> = Vec::new();
    let mut off: Vec<String> = [
        // a second, empty page process kept ready for a tab that never comes
        "SpareRendererForSitePerProcess",
        // the desktop's media keys belong to the music player
        "HardwareMediaKeyHandling", "MediaSessionService",
        // things that talk to Google or look around the network
        "MediaRouter", "OptimizationHints", "Translate", "AutofillServerCommunication", "CertificateTransparencyComponentUpdater",
        "InterestFeedContentSuggestions", "ChromeWhatsNewUI",
        "BackForwardCache",
        // washed-out colours on Wayland
        "WaylandWpColorManagerV1",
    ].map(String::from).to_vec();
    // (not disable-sync: spellcheck stops working with it)
    let mut plain: Vec<(String, Option<String>)> = ["disable-background-networking", "disable-component-update", "disable-domain-reliability",
        "disable-breakpad", "no-pings", "no-first-run", "disable-default-apps", "metrics-recording-only"]
        .map(|x| (x.to_owned(), None)).to_vec();
    plain.push(("autoplay-policy".into(), Some("no-user-gesture-required".into())));
    if !app.on("hardwareAcceleration") {
        plain.push(("disable-gpu".into(), None));
    } else {
        if app.on("hardwareVideoEncoding") {
            on.push("AcceleratedVideoEncoder".into());
        }
        if app.on("hardwareVideoAcceleration") {
            on.extend(["AcceleratedVideoDecoder", "AcceleratedVideoDecodeLinuxGL", "AcceleratedVideoDecodeLinuxZeroCopyGL"].map(String::from));
        }
    }
    if app.on("disableSmoothScroll") {
        plain.push(("disable-smooth-scrolling".into(), None));
    }
    if app.on("middleClickAutoscroll") {
        plain.push(("enable-blink-features".into(), Some("MiddleClickAutoscroll".into())));
    }
    // what the user typed under "Launch Arguments"
    for a in store::state().text("launchArguments").split_whitespace().filter_map(|a| a.strip_prefix("--")) {
        let (k, v) = a.split_once('=').map_or((a, None), |(k, v)| (k, Some(v.trim_matches('"').to_owned())));
        match (k, v) {
            ("enable-features", Some(v)) => on.extend(v.split(',').map(String::from)),
            ("disable-features", Some(v)) => off.extend(v.split(',').map(String::from)),
            (k, v) => plain.push((k.into(), v)),
        }
    }
    let merged = |c: &CommandLine, name: &str, mut add: Vec<String>| {
        let have = t(&c.switch_value(Some(&s(name))));
        add.extend(have.split(',').filter(|x| !x.is_empty()).map(String::from));
        c.remove_switch(Some(&s(name)));
        if !add.is_empty() {
            c.append_switch_with_value(Some(&s(name)), Some(&s(&add.join(","))));
        }
    };
    on.retain(|f| !off.contains(f));
    merged(c, "enable-features", on);
    merged(c, "disable-features", off);
    for (k, v) in plain {
        match v {
            _ if c.has_switch(Some(&s(&k))) != 0 => {}
            Some(v) => c.append_switch_with_value(Some(&s(&k)), Some(&s(&v))),
            None => c.append_switch(Some(&s(&k))),
        }
    }
}

/// Logging out, `kill` and Ctrl+C close the app properly, so a fresh login and open files are saved.
fn quit_on_signal() {
    static PIPE: AtomicU32 = AtomicU32::new(0);
    extern "C" fn stop(_: i32) {
        // SAFETY: write() is allowed in a signal handler
        unsafe { libc::write(PIPE.load(Ordering::Relaxed) as i32, [0u8].as_ptr().cast(), 1) };
    }
    let Ok((mut read, write)) = std::io::pipe() else { return };
    PIPE.store(std::os::fd::IntoRawFd::into_raw_fd(write) as u32, Ordering::Relaxed);
    for signal in [libc::SIGTERM, libc::SIGINT, libc::SIGHUP] {
        // SAFETY: `stop` lives as long as the program
        unsafe { libc::signal(signal, stop as *const () as libc::sighandler_t) };
    }
    std::thread::spawn(move || {
        if std::io::Read::read_exact(&mut read, &mut [0]).is_ok() {
            ui(|| quit(false));
        }
    });
}

pub fn run(args: Vec<String>) -> i32 {
    // the engine uses the system's memory allocator, which otherwise sets aside room for every thread
    // SAFETY: no other thread exists yet
    unsafe {
        libc::mallopt(libc::M_ARENA_MAX, 2);
        std::env::set_var("MALLOC_ARENA_MAX", "2");
    }
    let _ = api_hash(sys::CEF_API_VERSION_LAST, 0);
    let main_args = cef::args::Args::new();
    let mut app = App_::new();
    let code = execute_process(Some(main_args.as_main_args()), Some(&mut app), std::ptr::null_mut());
    if code >= 0 {
        return code;
    }
    let has = |f: &str| args.iter().any(|a| a == f);
    let _ = FLAGS.set(Flags {
        minimized: has("--start-minimized") || has("-m"),
        vanilla: has("--vanilla"),
        devtools: has("--devtools"),
        link: args.iter().find(|a| a.starts_with("discord://")).cloned(),
    });
    if !paths().res.join("client/renderer.js").exists() {
        os::ask("[MEPHEDRONE]", "Part of the program is missing. Please install [MEPHEDRONE] again.", "OK");
        return 1;
    }
    if !os::sandbox_works() {
        let text = "Your system blocks the sandbox that keeps websites away from your files, and [MEPHEDRONE] won't start without it.\n\nTo allow it until the next restart, run this in a terminal and start [MEPHEDRONE] again:\n\nsudo sysctl -w kernel.apparmor_restrict_unprivileged_userns=0";
        eprintln!("{text}");
        os::ask("[MEPHEDRONE]", text, "OK");
        return 1;
    }
    copy_dictionaries();
    csp::migrate_theme_links();
    let exe_dir = store::program_dir();
    let helper = exe_dir.join("helper"); // only in the AppImage
    let dir = |p: PathBuf| s(&p.to_string_lossy());
    let settings = Settings {
        root_cache_path: dir(paths().profile.clone()),
        cache_path: dir(paths().profile.join("Default")),
        browser_subprocess_path: if helper.exists() { dir(helper) } else { Default::default() },
        resources_dir_path: dir(exe_dir.clone()),
        locales_dir_path: dir(exe_dir.join("locales")),
        log_file: dir(paths().profile.join("engine.log")),
        log_severity: LogSeverity::ERROR,
        persist_session_cookies: 1,
        background_color: background(),
        user_agent: s(&format!("Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/{} Safari/537.36", chrome_version())),
        ..Default::default()
    };
    if initialize(Some(main_args.as_main_args()), Some(&settings), Some(&mut app), std::ptr::null_mut()) != 1 {
        eprintln!("[MEPHEDRONE] the browser engine didn't start");
        return 1;
    }
    quit_on_signal();
    run_message_loop();
    UI.take();
    crate::rpc::stop();
    crate::audio::stop();
    tray::set(false);
    os::clean_up();
    shutdown();
    if RESTART.load(Ordering::Relaxed) {
        use std::os::unix::process::CommandExt;
        let again: Vec<_> = args.into_iter().filter(|a| !a.starts_with("discord://") && a != "-m" && a != "--start-minimized").collect();
        let launcher = std::env::var("MEPH_LAUNCHER").ok().filter(|l| !l.is_empty()).map(PathBuf::from);
        if let Some(exe) = launcher.or_else(|| std::env::current_exe().ok()) {
            eprintln!("[MEPHEDRONE] {}", std::process::Command::new(exe).args(again).exec());
        }
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn who_is_discord() {
        for ok in ["https://discord.com", "https://discord.com/app", "https://ptb.discord.com/x"] {
            assert!(is_discord(ok), "{ok}");
        }
        for no in ["http://discord.com", "https://discord.com.evil.net", "https://evil.net/discord.com", "https://discord.com@evil.net", "https://discord.com:444/", "about:blank", "https://x.discord.com"] {
            assert!(!is_discord(no), "{no}");
        }
    }
    #[test]
    fn links_and_tracking() {
        assert_eq!(link_path("discord://-/channels/@me").as_deref(), Some("/channels/@me"));
        assert_eq!(link_path("discord://x//evil.net"), None);
        assert_eq!(link_path("https://discord.com/x"), None);
        let is = |u: &str| is_tracking(&url::Url::parse(u).unwrap());
        assert!(is("https://discord.com/api/v9/science") && is("https://discord.com/api/v10/metrics/v2") && is("https://o1.ingest.sentry.io/x"));
        assert!(!is("https://discord.com/api/v9/channels/1/messages") && !is("https://discord.com/science"));
    }
    #[test]
    fn small_things() {
        assert_eq!(colour("rgb(17, 14, 25)"), Some(0xff11_0e19));
        assert_eq!(colour("#110e19"), Some(0xff11_0e19));
        assert_eq!((colour("red"), colour("#é1234")), (None, None));
        assert_eq!(one_byte("a…é🐦"), "a\\u2026é\\ud83d\\udc26".as_bytes());
    }
}
