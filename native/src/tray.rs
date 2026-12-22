//! Tray icon, and the number on the taskbar button.
use crate::engine;
use crate::store::{self, paths};
use ksni::blocking::{Handle, TrayMethods};
use ksni::menu::{MenuItem, StandardItem};
use serde_json::json;
use std::collections::HashMap;
use std::sync::Mutex;

struct Tray {
    look: &'static str,
}
static TRAY: Mutex<Option<Handle<Tray>>> = Mutex::new(None);
static LOOK: Mutex<&'static str> = Mutex::new("tray");

const LOOKS: [(&str, &str); 6] = [("tray", "tray/tray.png"), ("trayUnread", "tray/trayUnread.png"), ("traySpeaking", "tray/speaking.png"),
    ("trayIdle", "tray/idle.png"), ("trayMuted", "tray/muted.png"), ("trayDeafened", "tray/deafened.png")];

/// Pictures the user may replace with their own.
pub fn asset(name: &str) -> Option<std::path::PathBuf> {
    let default = if name == "splash" { "tray.png" } else { LOOKS.iter().find(|l| l.0 == name)?.1 };
    let own = paths().assets.join(name);
    Some(if own.exists() { own } else { paths().res.join("static").join(default) })
}

fn item(label: &str, f: impl Fn() + Send + Sync + 'static) -> MenuItem<Tray> {
    StandardItem { label: label.into(), activate: Box::new(move |_| f()), ..Default::default() }.into()
}

impl ksni::Tray for Tray {
    fn id(&self) -> String {
        "mephedrone".into()
    }
    fn title(&self) -> String {
        "[MEPHEDRONE]".into()
    }
    fn icon_pixmap(&self) -> Vec<ksni::Icon> {
        let img = asset(self.look).and_then(|p| std::fs::read(p).ok()).and_then(|b| image::load_from_memory(&b).ok());
        img.map(|i| {
            let i = i.thumbnail(64, 64).into_rgba8();
            let (width, height) = (i.width() as i32, i.height() as i32);
            ksni::Icon { width, height, data: i.pixels().flat_map(|p| [p[3], p[0], p[1], p[2]]).collect() }
        }).into_iter().collect()
    }
    fn activate(&mut self, _x: i32, _y: i32) {
        let hide = store::app().on("clickTrayToShowHide");
        engine::ui(move || engine::show_main(hide));
    }
    fn menu(&self) -> Vec<MenuItem<Self>> {
        vec![
            item("Open", || engine::ui(|| engine::show_main(false))),
            item("Mute / unmute", || engine::emit("voice.mute", json!(null))),
            item("Deafen / undeafen", || engine::emit("voice.deaf", json!(null))),
            MenuItem::Separator,
            item("About", || engine::ui(engine::open_about)),
            item("Restart", || engine::ui(|| engine::quit(true))),
            item("Quit", || engine::ui(|| engine::quit(false))),
        ]
    }
}

pub fn set(on: bool) {
    let mut t = TRAY.lock().unwrap();
    if !on {
        if let Some(h) = t.take() {
            h.shutdown();
        }
    } else if t.is_none() {
        match (Tray { look: *LOOK.lock().unwrap() }).spawn() {
            Ok(h) => *t = Some(h),
            Err(e) => eprintln!("[tray] {e}"),
        }
    }
}

/// Without a tray, closing the window must quit; otherwise nobody could get it back.
pub fn there() -> bool {
    TRAY.lock().unwrap().is_some()
}

pub fn look(name: &str) {
    let Some(name) = LOOKS.iter().map(|l| l.0).find(|l| *l == name) else { return };
    *LOOK.lock().unwrap() = name;
    refresh();
}
pub fn refresh() {
    let look = *LOOK.lock().unwrap();
    let handle = TRAY.lock().unwrap().clone();
    // off this thread: it waits for the desktop to answer
    std::thread::spawn(move || handle.map(|h| h.update(|t| t.look = look)));
}

pub fn badge(count: i64) {
    static BUS: Mutex<Option<zbus::blocking::Connection>> = Mutex::new(None);
    std::thread::spawn(move || {
        let mut bus = BUS.lock().unwrap();
        if bus.is_none() {
            *bus = zbus::blocking::Connection::session().ok();
        }
        let count = count.max(0);
        let what: HashMap<&str, zbus::zvariant::Value> = HashMap::from([("count", count.into()), ("count-visible", (count > 0).into())]);
        if let Some(b) = &*bus {
            let _ = b.emit_signal(None::<&str>, "/com/canonical/unity/launcherentry/1", "com.canonical.Unity.LauncherEntry", "Update",
                &("application://mephedrone.desktop", what));
        }
    });
}
