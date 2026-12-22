//! [MEPHEDRONE]'s encrypted messages and link safety for Discord Phoenix, as a Sunbird plugin.
//!
//! Sunbird sends a message as it was typed if a plugin crashes or takes over 100 ms. So nothing here may panic, the
//! slow part (making a key) runs in small steps, and a message is checked twice: as it is sent and as the request
//! leaves. In a chat that is set to encrypted, whatever can't be encrypted is not sent.
use exports::sunbird::plugin::{commands_handler::Outcome, discord_write_handler, messages_handler, rewrite_handler, ui_handler::Event as UiEvent};
use meph_core::{links, seal};
use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use sunbird::plugin::{
    commands::{Command, register},
    discord::{Method, Request, Response, Route},
    discord_write::{Interceptor, intercept_requests, intercept_responses},
    entities::{Body, Message},
    gateway::{Filter, Payload, Subscription},
    host::{now, sleep},
    messages::{SendHook, hook_send, is_preview},
    rewrite::intercept,
    storage,
    types::Place,
    ui::{self, Align, Button, ButtonStyle, Component, Decorator, Dialog, DialogSize, Input, InputStyle, Mounted, Node, Piece, Rendered, Space, Stack, Text, TextStyle, UiError},
};
use sunbird_sdk::{Api, Decoration, Event};

#[derive(sunbird_sdk::Settings)]
struct Options {
    #[setting(key = "readerLink", title = "Let friends without the plugin read along", description = "Adds a link to a web page where they can type the passphrase", default = true)]
    reader_link: bool,
    #[setting(key = "cleanLinks", title = "Clean links", description = "Takes tracking out of links you send and see", default = true)]
    clean_links: bool,
    #[setting(key = "warnLinks", title = "Warn about bad links", description = "IP loggers, fake Discord and Steam sites, login QR links", default = true)]
    warn_links: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, sunbird_sdk::Tag)]
enum Hook {
    All,
    Encrypt,
    Root,
    Passphrase,
    Save,
    Switch,
    Forget,
}

#[derive(Clone, Copy)]
struct Chat {
    /// Nothing while it is being made, or if it was damaged on disk
    key: Option<seal::Key>,
    on: bool,
}
/// What is drawn under a message
#[derive(Clone, Default)]
struct Note {
    sealed: bool,
    warning: Option<String>,
}
struct Open {
    chat: u64,
    typed: String,
    _shown: Mounted,
}
struct Hooks {
    _send: SendHook,
    _events: [Subscription; 2],
    _requests: [Interceptor; 5],
    _command: Command,
    notes: Option<Decorator>,
}
const NOTES_KEPT: usize = 5000;

thread_local! {
    static CHATS: RefCell<BTreeMap<u64, Chat>> = const { RefCell::new(BTreeMap::new()) };
    static NOTES: RefCell<BTreeMap<u64, Note>> = const { RefCell::new(BTreeMap::new()) };
    static OPEN: RefCell<Option<Open>> = const { RefCell::new(None) };
    static HOOKS: RefCell<Option<Hooks>> = const { RefCell::new(None) };
    static SEALED: Cell<u64> = const { Cell::new(0) };
}

// ---------- keys ----------

/// On disk: `"1:<key>"`, 1 = on
fn load() {
    let chats = storage::keys().into_iter().filter_map(|name| {
        let id = name.strip_prefix("chat-")?.parse().ok()?;
        let saved = storage::get(&name).unwrap_or_default();
        let (on, key) = saved.trim_matches('"').split_once(':').unwrap_or(("1", ""));
        Some((id, Chat { key: seal::key_from(key), on: on != "0" }))
    });
    CHATS.set(chats.collect());
}
fn chat(id: u64) -> Option<Chat> {
    CHATS.with_borrow(|c| c.get(&id).copied())
}
/// Only takes hold if it reached the disk.
fn keep(id: u64, chat: Chat) -> bool {
    let Some(key) = chat.key else { return false };
    let saved = storage::set(&format!("chat-{id}"), &format!("\"{}:{}\"", u8::from(chat.on), seal::key_text(&key))).is_ok();
    if saved {
        CHATS.with_borrow_mut(|c| c.insert(id, chat));
    }
    saved
}
fn forget(id: u64) {
    storage::delete(&format!("chat-{id}"));
    CHATS.with_borrow_mut(|c| c.remove(&id));
}
async fn make_key(id: u64, passphrase: String) {
    let before = chat(id);
    // on from now, so nothing slips out while the key is being made
    CHATS.with_borrow_mut(|c| c.insert(id, Chat { key: None, on: true }));
    let mut work = seal::key(&id.to_string(), &passphrase);
    let key = loop {
        if let Some(key) = work.run(2000) {
            break key;
        }
        sleep(1).await;
    };
    if keep(id, Chat { key: Some(key), on: true }) {
        ui::toast("🔒 This chat is encrypted now. Your friends need the same passphrase.");
        return;
    }
    CHATS.with_borrow_mut(|c| match before {
        Some(b) => c.insert(id, b),
        None => c.remove(&id),
    });
    ui::toast("Couldn't save the key. This chat is NOT encrypted.");
}

// ---------- messages ----------

fn encrypt(id: u64, text: &str) -> Result<String, String> {
    let key = chat(id).and_then(|c| c.key).ok_or("Not sent: the key for this chat isn't ready. Try again, or type /encrypt")?;
    if text.len() > seal::MAX_PLAIN {
        if !is_preview() {
            ui::copy(text);
        }
        return Err("Not sent: too long to encrypt. It's in your clipboard, send it in parts.".into());
    }
    let count = SEALED.get().wrapping_add(1);
    SEALED.set(count);
    let body = seal::seal(&key, seal::nonce(&key, now(), count, text), text).ok_or("Not sent: couldn't encrypt it")?;
    Ok(seal::wrap(&id.to_string(), &body, Options::load().reader_link.then_some(seal::READER)))
}
fn complain(why: &str) {
    if !is_preview() {
        ui::toast(why);
    }
}
/// What to do with the text of a message that has to be encrypted. Nothing: it already is.
fn protect(id: u64, text: &str) -> Result<Option<String>, String> {
    if text.is_empty() || seal::is_sealed(text) {
        return Ok(None);
    }
    if seal::body(text).is_some() {
        return Err("Not sent: another plugin changed the encrypted message".into());
    }
    encrypt(id, text).map(Some)
}

fn note(id: u64, change: impl FnOnce(&mut Note)) {
    NOTES.with_borrow_mut(|n| {
        change(n.entry(id).or_default());
        if n.len() > NOTES_KEPT {
            n.pop_first();
        }
    });
    HOOKS.with_borrow(|h| {
        if let Some(d) = h.as_ref().and_then(|h| h.notes.as_ref()) {
            d.invalidate(Some(id));
        }
    });
}
/// Makes a message from Discord readable and safe to look at.
fn show(message: &Message, chat_id: u64, options: &Options) {
    let (Some(id), Some(mut text)) = (message.id(), message.content()) else { return };
    let mut changed = false;
    let known = || chat(chat_id)?.key;
    if seal::is_sealed(&text)
        && let Some(plain) = known().zip(seal::body(&text)).and_then(|(key, body)| seal::open(&key, body))
    {
        text = plain;
        changed = true;
        note(id, |n| n.sealed = true);
    }
    if options.clean_links && text.contains('?') {
        let clean = links::clean_text(&text);
        changed |= clean != text;
        text = clean;
    }
    if changed {
        let _ = message.set_content(&text);
    }
    let bad = if options.warn_links { links::find_flagged(&text) } else { vec![] };
    let warning = (!bad.is_empty()).then(|| bad.iter().map(|v| format!("⚠️ {}: {}", v.host, v.why)).collect::<Vec<_>>().join("\n"));
    if warning.is_some() || NOTES.with_borrow(|n| n.get(&id).is_some_and(|n| n.warning.is_some())) {
        note(id, |n| n.warning = warning);
    }
    if let Some(quoted) = message.referenced() {
        show(&quoted, chat_id, options);
    }
}

// ---------- the /encrypt window ----------

fn open_window(chat_id: u64) -> Result<(), UiError> {
    let now = chat(chat_id);
    let root = Node::create(Hook::Root.into(), &Component::Column(Stack { gap: Space::Sm, align: Align::Stretch, wrap: false }))?;
    let text = |value: &str, style| Node::create(Hook::Root.into(), &Component::Text(Text { value: value.into(), style, color: None }));
    let button = |tag: Hook, label: &str, style| Node::create(tag.into(), &Component::Button(Button { label: label.into(), icon: None, style, active: false, disabled: false }));
    let state = match now {
        None => "Everyone who should read this chat needs the same passphrase. Tell them in person or in another app, not here.",
        Some(Chat { on: true, .. }) => "This chat is encrypted. Files, polls and stickers are not.",
        Some(_) => "Encryption is off. Old messages stay readable for you.",
    };
    root.insert(&text(state, TextStyle::Muted)?, None);
    root.insert(&Node::create(Hook::Passphrase.into(), &Component::Input(Input { initial: String::new(), placeholder: format!("Passphrase, at least {} characters", seal::MIN_PASSPHRASE), style: InputStyle::Plain, multiline: false }))?, None);
    let footer = Node::create(Hook::Root.into(), &Component::Row(Stack { gap: Space::Sm, align: Align::Center, wrap: false }))?;
    if let Some(c) = now {
        footer.insert(&button(Hook::Forget, "Forget passphrase", ButtonStyle::Danger)?, None);
        footer.insert(&button(Hook::Switch, if c.on { "Turn off" } else { "Turn on" }, ButtonStyle::Secondary)?, None);
    }
    footer.insert(&button(Hook::Save, if now.is_some() { "Change passphrase" } else { "Encrypt this chat" }, ButtonStyle::Primary)?, None);
    let shown = ui::open_dialog(&Dialog { title: "🔒 Encrypted chat".into(), subtitle: None, size: DialogSize::Small }, &root, Some(&footer))?;
    OPEN.set(Some(Open { chat: chat_id, typed: String::new(), _shown: shown }));
    Ok(())
}

struct MephedronePrivacy;

#[sunbird_sdk::plugin(
    settings: Options,
    tags: Hook,
    grants: [messages, rewrite, discord_write, http],
    description: "Encrypted messages (type /encrypt), tracking-free links and warnings about bad ones",
    version: "0.1.0",
    min_sunbird: "2026.12.21.2048",
    author: "Shelf22",
)]
impl Plugin for MephedronePrivacy {
    async fn init() -> Result<(), String> {
        load();
        let any = || Filter { channel: None, guild: None, author: None };
        let route = |method, api: Api| Route { method: Some(method), endpoint: api.into() };
        let hooks = Hooks {
            _send: hook_send(Hook::All.into()),
            _events: [intercept(Hook::All.into(), Event::MessageCreate.name(), any())?, intercept(Hook::All.into(), Event::MessageUpdate.name(), any())?],
            _requests: [
                intercept_requests(Hook::All.into(), &route(Method::Post, Api::Messages)),
                intercept_requests(Hook::All.into(), &route(Method::Post, Api::Attachments)),
                intercept_requests(Hook::All.into(), &route(Method::Patch, Api::Message)),
                intercept_responses(Hook::All.into(), &Route { method: None, endpoint: Api::Messages.into() }),
                intercept_responses(Hook::All.into(), &route(Method::Get, Api::Pins)),
            ],
            _command: register(Hook::Encrypt.into(), "encrypt", "Encrypt this chat, or change its passphrase", None)?,
            notes: ui::decorate(Hook::All.into(), Decoration::MessageContent.name(), 0).ok(),
        };
        HOOKS.set(Some(hooks));
        Ok(())
    }

    fn send(_: Hook, text: String, place: Place) -> messages_handler::Verdict {
        use messages_handler::Verdict;
        let options = Options::load();
        let clean = if options.clean_links { links::clean_text(&text) } else { text.clone() };
        let secret = place.channel.filter(|id| chat(*id).is_some_and(|c| c.on));
        match secret.map(|id| protect(id, &clean)) {
            Some(Ok(Some(sealed))) => Verdict::Replace(sealed),
            Some(Err(why)) => {
                complain(&why);
                Verdict::Drop
            }
            _ if clean != text => Verdict::Replace(clean),
            _ => Verdict::Keep,
        }
    }

    fn discord_request(_: Hook, request: Request, body: &Body) -> discord_write_handler::RequestVerdict {
        use discord_write_handler::RequestVerdict;
        let Some(id) = request.channel else { return RequestVerdict::Keep };
        let was_sealed = |m: u64| NOTES.with_borrow(|n| n.get(&m).is_some_and(|n| n.sealed));
        // an edit of a sealed message stays sealed, also when the chat has been turned off since
        if !chat(id).is_some_and(|c| c.on) && !request.message.is_some_and(was_sealed) {
            return RequestVerdict::Keep;
        }
        let stop = |why: &str| {
            complain(why);
            RequestVerdict::Drop
        };
        const FILES: &str = "Not sent: files and polls can't be encrypted. Turn encryption off with /encrypt to send them.";
        if request.endpoint.as_deref() == Some(Api::Attachments.name()) {
            return stop(FILES);
        }
        let messages = body.messages();
        if messages.is_empty() {
            return stop("Not sent: this can't be encrypted");
        }
        for m in messages {
            if matches!(request.method, Method::Post) && (!m.attachments().is_empty() || m.json().get("poll").is_some_and(|p| p.to_text() != "null")) {
                return stop(FILES);
            }
            match protect(id, &m.content().unwrap_or_default()) {
                Ok(None) => {}
                Ok(Some(sealed)) if m.set_content(&sealed).is_ok() => {}
                Ok(Some(_)) => return stop("Not sent: couldn't encrypt it"),
                Err(why) => return stop(&why),
            }
        }
        RequestVerdict::Keep
    }

    fn rewrite(_: Hook, payload: &Payload) -> rewrite_handler::Verdict {
        if let Some((m, chat)) = payload.message().zip(payload.channel()) {
            show(&m, chat, &Options::load());
        }
        rewrite_handler::Verdict::Keep
    }

    /// Keeps the changes made to the messages in `body`.
    async fn discord_rewrite_response(_: Hook, request: Request, status: u16, body: &Body) -> Option<Response> {
        if let Some(chat) = request.channel.filter(|_| (200..300).contains(&status)) {
            let options = Options::load();
            for m in body.messages() {
                show(&m, chat, &options);
            }
        }
        None
    }

    fn render(_: Hook, id: u64) -> Option<Rendered> {
        let note = NOTES.with_borrow(|n| n.get(&id).cloned())?;
        let piece = |text: String, color| Piece { text, color: Some(color), icons: vec![] };
        let mut pieces = vec![];
        if let Some(w) = note.warning {
            pieces.push(piece(w, 0xffff_5555));
        }
        if note.sealed {
            pieces.push(piece(if pieces.is_empty() { "🔒 encrypted" } else { "\n🔒 encrypted" }.into(), 0xff88_8888));
        }
        (!pieces.is_empty()).then_some(Rendered { pieces, tint: None })
    }

    async fn command(_: Hook, _args: String, place: Place) -> Outcome {
        let opened = match place.channel {
            Some(id) => open_window(id).map_err(|e| e.name().to_owned()),
            None => Err("open a chat first".into()),
        };
        opened.map_or_else(|why| Outcome::Reply(format!("Couldn't open it: {why}")), |()| Outcome::None)
    }

    async fn ui_event(tag: Hook, event: UiEvent, _: Place) {
        let typed = |text: String| {
            OPEN.with_borrow_mut(|o| {
                if let Some(o) = o {
                    o.typed = text;
                }
            });
        };
        match (tag, event) {
            (Hook::Passphrase, UiEvent::Input(text)) => return typed(text),
            (Hook::Passphrase, UiEvent::Submit(text)) => typed(text),
            (Hook::Root, UiEvent::Dismissed) => return OPEN.set(None),
            (Hook::Save | Hook::Switch | Hook::Forget, UiEvent::Press) => {}
            _ => return,
        }
        let Some(Open { chat: id, typed, _shown }) = OPEN.take() else { return };
        match tag {
            Hook::Forget => {
                forget(id);
                ui::toast("Passphrase forgotten. This chat is not encrypted.");
            }
            Hook::Switch => {
                let Some(c) = chat(id) else { return };
                let said = match (keep(id, Chat { on: !c.on, ..c }), c.on) {
                    (false, _) => "Couldn't change it",
                    (true, true) => "Encryption is off in this chat",
                    (true, false) => "🔒 Encryption is on in this chat",
                };
                ui::toast(said);
            }
            _ if typed.encode_utf16().count() < seal::MIN_PASSPHRASE => {
                ui::toast(&format!("Too short: use at least {} characters", seal::MIN_PASSPHRASE));
                OPEN.set(Some(Open { chat: id, typed, _shown }));
            }
            _ => {
                drop(_shown);
                make_key(id, typed).await;
            }
        }
    }
}
