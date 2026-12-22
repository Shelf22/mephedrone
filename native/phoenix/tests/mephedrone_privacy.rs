//! Run by native/phoenix/test.sh in Sunbird's stand-in for Discord: no Discord, account or network involved.
use plugin_harness::{App, Channel, Draft, Event, Message, Read, scenario};

/// The ID of the stand-in's first chat
const CHAT_ID: u64 = 1 << 50;
const PASS: &str = "correct horse battery";

/// Opens a chat and encrypts it the way a person would.
fn secret_chat(app: &App) -> Channel {
    let chat = app.dm().open();
    set_passphrase(app, PASS);
    // nothing may slip out while the key is still being made
    assert!(app.post(Draft::new("too early")).is_none());
    app.wait_until("the key is made", |app| app.toasts().iter().any(|t| t.starts_with('🔒')));
    assert_eq!(app.toasts().len(), 2);
    chat
}
fn set_passphrase(app: &App, pass: &str) {
    let _ = app.command("encrypt", "");
    let window = app.page();
    window.type_text(0, pass);
    let save = window.buttons().iter().position(|b| b.starts_with("Encrypt") || b.starts_with("Change")).unwrap();
    app.page().press(save);
}
fn press(app: &App, label: &str) {
    let _ = app.command("encrypt", "");
    let page = app.page();
    page.press(page.buttons().iter().position(|b| *b == label).unwrap());
}
fn is_sealed(text: &str, chat: Channel) -> bool {
    text.starts_with(&format!("🔒 Encrypted message ([MEPHEDRONE]). Read it: <https://shelf22.github.io/mephedrone/r#c={}&m=", chat.id())) && text.ends_with('>')
}

scenario!(other_chats_stay_as_they_are, |app| {
    let _chat = app.dm().open();
    assert_eq!(app.post(Draft::new("hello").attachment("a.png")).unwrap().content(), "hello");
});

scenario!(a_message_goes_out_sealed_and_comes_back_readable, |app| {
    let chat = secret_chat(app);
    let text = "meet at 5, https://example.com/map?id=3 é🐦";
    let sent = app.post(Draft::new(text)).unwrap();
    assert!(is_sealed(sent.content(), chat), "{}", sent.content());
    let again = app.post(Draft::new(text)).unwrap();
    assert_ne!(sent.content(), again.content());

    let message = Message::new(900).in_channel(chat.id()).saying(sent.content());
    assert_eq!(app.receive(Event::MessageCreate, &message).unwrap().content(), text);
    let history: Vec<serde_json::Value> = app.reads(Read::Messages { channel: chat.id() }, &[&message]);
    assert_eq!(history[0]["content"], text);
    // someone else's chat, or a changed message
    let elsewhere = Message::new(901).in_channel(5).saying(sent.content());
    assert_eq!(app.receive(Event::MessageCreate, &elsewhere).unwrap().content(), sent.content());
    let broken = sent.content().replace("&m=", "&m=A");
    assert_eq!(app.receive(Event::MessageCreate, &Message::new(902).in_channel(chat.id()).saying(&broken)).unwrap().content(), broken);
});

scenario!(reads_what_the_desktop_app_wrote, |app| {
    // the message is from tools/vault-vectors.mjs (WebCrypto)
    let chat = secret_chat(app);
    assert_eq!(chat.id(), CHAT_ID);
    let message = Message::new(900).in_channel(chat.id()).saying("🔒 Encrypted message ([MEPHEDRONE]). Read it: <https://shelf22.github.io/mephedrone/r#c=1125899906842624&m=CQkJCQkJCQkJCQkJXmS-kVDJWaaeiyoilYg-l-nnXbDMaV3xRasVlIx2MXVo2fISla6hJnHy3A>");
    assert_eq!(app.receive(Event::MessageCreate, &message).unwrap().content(), "from the desktop app é🐦");
});

scenario!(what_cant_be_encrypted_is_not_sent, |app| {
    let _chat = secret_chat(app);
    assert!(app.post(Draft::new("look").attachment("a.png")).is_none());
    assert!(app.post(Draft::new("").attachment("a.png")).is_none());
    assert!(app.post(Draft::new(&"x".repeat(1351))).is_none());
    assert_eq!(app.copied(), ["x".repeat(1351)]);
    assert!(app.post(Draft::new(&"🐦".repeat(1350 / 4))).unwrap().content().encode_utf16().count() <= 2000);
    // a sealed message with something typed behind it
    let sealed = app.send("hi").unwrap();
    assert!(app.send(&format!("{sealed} and my address")).is_none());
});

/// What leaves for Discord when the client sends `body` without asking the plugin's send hook first.
fn request(method: &str, path: &str, body: &str) -> Option<String> {
    let url = format!("https://discord.com/api/v9/channels/{CHAT_ID}/{path}");
    match phoenix_runtime::discord::observe_request(method, &url, &[], body.as_bytes()) {
        phoenix_runtime::discord::Observed::Now(action) => action.outgoing(body.into()).map(|b| String::from_utf8(b).unwrap()),
        phoenix_runtime::discord::Observed::Later(_) => panic!("held back"),
    }
}

scenario!(the_second_check_catches_what_the_first_missed, |app| {
    let chat = secret_chat(app);
    let content = |body: &str| serde_json::from_str::<serde_json::Value>(body).unwrap()["content"].as_str().unwrap().to_owned();
    assert!(is_sealed(&content(&request("POST", "messages", r#"{"content":"secret"}"#).unwrap()), chat));
    assert!(is_sealed(&content(&request("PATCH", "messages/900", r#"{"content":"secret"}"#).unwrap()), chat));
    assert_eq!(request("POST", "messages", r#"{"content":"","sticker_ids":["1"]}"#).as_deref(), Some(r#"{"content":"","sticker_ids":["1"]}"#));
    assert_eq!(request("POST", "messages", r#"{"content":"","poll":{"question":{"text":"secret"}}}"#), None);
    assert_eq!(request("POST", "messages", "--form\r\nsecret"), None);
    assert_eq!(request("POST", "attachments", r#"{"files":[{"filename":"secret.png"}]}"#), None);
    // editing a sealed message after the chat was turned off
    let message = Message::new(900).in_channel(chat.id()).saying(&app.send("hi").unwrap());
    let _ = app.receive(Event::MessageCreate, &message);
    press(app, "Turn off");
    assert!(is_sealed(&content(&request("PATCH", "messages/900", r#"{"content":"secret"}"#).unwrap()), chat));
    assert_eq!(content(&request("PATCH", "messages/901", r#"{"content":"open"}"#).unwrap()), "open");
});

scenario!(keys_survive_a_restart, |app| {
    let chat = secret_chat(app);
    let sealed = app.send("hi").unwrap();
    app.restart();
    assert!(is_sealed(&app.send("again").unwrap(), chat));
    let message = Message::new(900).in_channel(chat.id()).saying(&sealed);
    assert_eq!(app.receive(Event::MessageCreate, &message).unwrap().content(), "hi");
});

scenario!(turning_it_off_and_forgetting, |app| {
    let chat = secret_chat(app);
    let sealed = app.send("hi").unwrap();
    let message = Message::new(900).in_channel(chat.id()).saying(&sealed);
    press(app, "Turn off");
    assert_eq!(app.send("open").as_deref(), Some("open"));
    assert_eq!(app.receive(Event::MessageCreate, &message).unwrap().content(), "hi");
    press(app, "Turn on");
    assert!(is_sealed(&app.send("closed").unwrap(), chat));
    press(app, "Forget passphrase");
    assert_eq!(app.receive(Event::MessageUpdate, &message).unwrap().content(), sealed);
});

scenario!(a_short_passphrase_changes_nothing, |app| {
    let _chat = app.dm().open();
    set_passphrase(app, "short");
    assert_eq!(app.toasts(), ["Too short: use at least 12 characters"]);
    assert_eq!(app.send("hello").as_deref(), Some("hello"));
});

scenario!(damaged_keys_block_instead_of_leaking, storage = Some(r#"{"chat-1125899906842624": "1:garbage"}"#), |app| {
    let chat = app.dm().open();
    assert_eq!(chat.id(), CHAT_ID);
    assert!(app.post(Draft::new("secret")).is_none());
});

scenario!(cleans_and_warns_about_links, |app| {
    let _chat = app.dm().open();
    assert_eq!(app.send("(https://a.com/x?utm_source=1&id=3)").as_deref(), Some("(https://a.com/x?id=3)"));
    let message = Message::new(900).saying("free: https://grabify.link/abc https://b.com/?fbclid=1");
    assert_eq!(app.receive(Event::MessageCreate, &message).unwrap().content(), "free: https://grabify.link/abc https://b.com/");
    let drawn = format!("{:?}", app.decorations(phoenix_runtime::Decoration::MessageContent, 900));
    assert!(drawn.contains("grabify.link: This is an IP logger"), "{drawn}");
    app.setting("cleanLinks").switch(false);
    app.setting("warnLinks").switch(false);
    assert_eq!(app.receive(Event::MessageUpdate, &message).unwrap().content(), "free: https://grabify.link/abc https://b.com/?fbclid=1");
    assert_eq!(app.decorations(phoenix_runtime::Decoration::MessageContent, 900).len(), 0);
});
