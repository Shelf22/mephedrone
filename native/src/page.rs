//! The part that runs inside the page's own process: puts the bridge in place before Discord's scripts start.
use crate::engine::{is_discord, s};
use cef::*;
use std::cell::{Cell, RefCell};

const BRIDGE: &str = include_str!("bridge.js");
const EDITOR_BRIDGE: &str = include_str!("editor-bridge.js");

thread_local! {
    /// The browser (window) that gets the bridge, and which one. Pop-outs and embeds never do.
    static OURS: RefCell<Vec<(i32, String)>> = const { RefCell::new(Vec::new()) };
    static PAGE: RefCell<Option<(V8Context, V8Value)>> = const { RefCell::new(None) };
    static BUSY: Cell<bool> = const { Cell::new(false) };
}

/// (channel, id, json) or (kind, id, ok, json)
pub fn message(name: &str, parts: &[&str], id: i32, ok: bool) -> Option<ProcessMessage> {
    let m = process_message_create(Some(&s(name)))?;
    let a = m.argument_list()?;
    a.set_int(0, id);
    a.set_int(1, i32::from(ok));
    for (i, p) in parts.iter().enumerate() {
        a.set_string(i + 2, Some(&s(p)));
    }
    Some(m)
}

fn arg(args: Option<&[Option<V8Value>]>, i: usize) -> Option<V8Value> {
    args?.get(i)?.clone()
}
fn arg_text(args: Option<&[Option<V8Value>]>, i: usize) -> Option<CefString> {
    let v = arg(args, i)?;
    (v.is_string() != 0).then(|| CefString::from(&v.string_value()))
}

wrap_v8_handler! {
    struct Native;

    impl V8Handler {
        fn execute(
            &self,
            _name: Option<&CefString>,
            _object: Option<&mut V8Value>,
            arguments: Option<&[Option<V8Value>]>,
            _retval: Option<&mut Option<V8Value>>,
            exception: Option<&mut CefString>,
        ) -> i32 {
            let fail = |why: &str| {
                if let Some(e) = exception {
                    e.try_set(why);
                }
                1
            };
            let Some(context) = v8_context_get_current_context() else { return fail("no page") };
            match arg_text(arguments, 0).map(|o| o.to_string()).as_deref() {
                Some("call") => {
                    let (Some(channel), Some(json)) = (arg_text(arguments, 1), arg_text(arguments, 3)) else { return fail("bad call") };
                    let id = arg(arguments, 2).map_or(0, |v| v.int_value());
                    let msg = process_message_create(Some(&s("call")));
                    if let (Some(frame), Some(mut m)) = (context.frame(), msg) {
                        if let Some(a) = m.argument_list() {
                            a.set_int(0, id);
                            a.set_string(1, Some(&channel));
                            a.set_string(2, Some(&json));
                        }
                        frame.send_process_message(ProcessId::BROWSER, Some(&mut m));
                    }
                    1
                }
                // a real script instead of eval(): its variables become the page's, like a <script> would
                Some("run") if BUSY.get() => {
                    let (Some(code), name) = (arg_text(arguments, 1), arg_text(arguments, 2)) else { return fail("bad script") };
                    let (mut ret, mut error) = (None, None);
                    if context.eval(Some(&code), name.as_ref(), 1, Some(&mut ret), Some(&mut error)) == 0 {
                        let why = error.map(|e| CefString::from(&e.message()).to_string()).unwrap_or_default();
                        eprintln!("[page] {}: {why}", name.map(|n| n.to_string()).unwrap_or_default());
                    }
                    1
                }
                _ => fail("not available"),
            }
        }
    }
}

/// Called when the new document is in place but before any of its scripts ran. (The moment the script
/// context is made is too early: notifications and screen capture don't exist in it yet.)
fn inject(browser: &mut Browser, frame: &mut Frame) {
    let id = browser.identifier();
    let Some(kind) = OURS.with_borrow(|o| o.iter().find(|x| x.0 == id).map(|x| x.1.clone())) else { return };
    let url = CefString::from(&frame.url()).to_string();
    let bridge = match kind.as_str() {
        "main" if is_discord(&url) => BRIDGE,
        "editor" if url.starts_with("equibop://app/") => EDITOR_BRIDGE,
        _ => return,
    };
    let Some(context) = frame.v8_context().filter(|_| frame.is_main() != 0) else { return };
    context.enter();
    let mut native = v8_value_create_function(Some(&s("native")), Some(&mut Native::new()));
    let (mut make, mut error) = (None, None);
    context.eval(Some(&s(bridge)), Some(&s("equibop://app/bridge.js")), 1, Some(&mut make), Some(&mut error));
    if let Some(e) = error {
        eprintln!("[page] bridge: {}", CefString::from(&e.message()));
    }
    BUSY.set(true);
    let receive = make.as_ref().and_then(|f| f.execute_function(None, Some(&[native.take()])));
    BUSY.set(false);
    if let Some(e) = make.and_then(|f| f.exception()) {
        eprintln!("[page] bridge: {}", CefString::from(&e.message()));
    }
    PAGE.set(receive.filter(|r| r.is_function() != 0).map(|r| (context.clone(), r)));
    context.exit();
}

wrap_load_handler! {
    struct PageLoads;

    impl LoadHandler {
        fn on_load_start(&self, browser: Option<&mut Browser>, frame: Option<&mut Frame>, _transition_type: TransitionType) {
            if let (Some(b), Some(f)) = (browser, frame) {
                inject(b, f);
            }
        }
    }
}

wrap_render_process_handler! {
    pub struct PageProcess;

    impl RenderProcessHandler {
        fn on_browser_created(&self, browser: Option<&mut Browser>, extra_info: Option<&mut DictionaryValue>) {
            let (Some(b), Some(info)) = (browser, extra_info) else { return };
            let kind = CefString::from(&info.string(Some(&s("mephedrone")))).to_string();
            if !kind.is_empty() {
                OURS.with_borrow_mut(|o| o.push((b.identifier(), kind)));
            }
        }

        fn on_browser_destroyed(&self, browser: Option<&mut Browser>) {
            if let Some(b) = browser {
                let id = b.identifier();
                OURS.with_borrow_mut(|o| o.retain(|x| x.0 != id));
            }
        }

        fn load_handler(&self) -> Option<LoadHandler> {
            Some(PageLoads::new())
        }

        fn on_context_released(&self, _browser: Option<&mut Browser>, _frame: Option<&mut Frame>, context: Option<&mut V8Context>) {
            let gone = PAGE.with_borrow(|p| match (p, context) {
                (Some((c, _)), Some(old)) => c.is_same(Some(old)) != 0,
                _ => false,
            });
            if gone {
                PAGE.set(None);
            }
        }

        fn on_process_message_received(&self, _browser: Option<&mut Browser>, _frame: Option<&mut Frame>, _source: ProcessId, message: Option<&mut ProcessMessage>) -> i32 {
            let Some(a) = message.and_then(|m| m.argument_list()) else { return 0 };
            let Some((mut context, receive)) = PAGE.with_borrow(Clone::clone) else { return 1 };
            let text = |i| v8_value_create_string(Some(&CefString::from(&a.string(i))));
            let args = [text(2), v8_value_create_int(a.int(0)), v8_value_create_bool(a.int(1)), text(3)];
            receive.execute_function_with_context(Some(&mut context), None, Some(&args));
            1
        }
    }
}
