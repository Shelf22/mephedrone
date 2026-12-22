//! Screen share: which windows and screens there are, with a small picture of each (X11).
//! On Wayland the desktop shows its own picker, so there is nothing to list here.
use base64::Engine;
use serde_json::{Value, json};
use std::sync::Mutex;
use x11rb::connection::Connection;
use x11rb::protocol::composite::ConnectionExt as _;
use x11rb::protocol::randr::ConnectionExt as _;
use x11rb::protocol::xproto::*;
use x11rb::rust_connection::RustConnection;

/// Only what the open picker shows may be looked at; otherwise the page could photograph any window.
static OFFERED: Mutex<Vec<String>> = Mutex::new(Vec::new());

pub fn wayland() -> bool {
    std::env::var_os("WAYLAND_DISPLAY").is_some_and(|v| !v.is_empty()) && std::env::var("XDG_SESSION_TYPE").is_ok_and(|v| v == "wayland")
}

struct X {
    c: RustConnection,
    root: Window,
}

impl X {
    fn open() -> Option<Self> {
        let (c, n) = x11rb::connect(None).ok()?;
        let root = c.setup().roots[n].root;
        c.composite_query_version(0, 4).ok()?.reply().ok()?; // has to be said before asking for window pictures
        Some(Self { c, root })
    }
    fn atom(&self, name: &str) -> Option<Atom> {
        Some(self.c.intern_atom(false, name.as_bytes()).ok()?.reply().ok()?.atom)
    }
    fn prop(&self, w: Window, name: &str) -> Option<GetPropertyReply> {
        let r = self.c.get_property(false, w, self.atom(name)?, AtomEnum::ANY, 0, 4096).ok()?.reply().ok()?;
        (r.value_len > 0).then_some(r)
    }
    fn title(&self, w: Window) -> Option<String> {
        let r = self.prop(w, "_NET_WM_NAME").or_else(|| self.prop(w, "WM_NAME"))?;
        Some(String::from_utf8_lossy(&r.value).into_owned())
    }
    /// JPEG as a data: link, at most `max_w` wide.
    fn picture(&self, d: Drawable, (x, y, w, h): (i16, i16, u16, u16), max_w: u32) -> Option<String> {
        let img = self.c.get_image(ImageFormat::Z_PIXMAP, d, x, y, w, h, !0).ok()?.reply().ok()?;
        let (w, h) = (u32::from(w), u32::from(h));
        if img.data.len() < (w * h * 4) as usize {
            return None; // not a 32-bit picture
        }
        let step = w.div_ceil(max_w).max(1);
        let (tw, th) = ((w / step).max(1), (h / step).max(1));
        let mut rgb = Vec::with_capacity((tw * th * 3) as usize);
        for ty in 0..th {
            for tx in 0..tw {
                // average of the block, so text doesn't turn into noise
                let (mut sum, mut n) = ([0u32; 3], 0);
                for dy in (0..step).step_by(step.div_ceil(3) as usize) {
                    for dx in (0..step).step_by(step.div_ceil(3) as usize) {
                        let i = (((ty * step + dy) * w + tx * step + dx) * 4) as usize;
                        (0..3).for_each(|k| sum[k] += u32::from(img.data[i + 2 - k]));
                        n += 1;
                    }
                }
                rgb.extend(sum.map(|s| (s / n) as u8));
            }
        }
        let mut out = Vec::new();
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 80)
            .encode(&rgb, tw, th, image::ExtendedColorType::Rgb8).ok()?;
        Some(format!("data:image/jpeg;base64,{}", base64::engine::general_purpose::STANDARD.encode(out)))
    }
    fn window_picture(&self, w: Window, max_w: u32) -> Option<String> {
        let g = self.c.get_geometry(w).ok()?.reply().ok()?;
        // with a compositor running this also works for covered windows
        let pix = self.c.generate_id().ok()?;
        if self.c.composite_name_window_pixmap(w, pix).ok()?.check().is_ok() {
            let p = self.picture(pix, (0, 0, g.width, g.height), max_w);
            let _ = self.c.free_pixmap(pix);
            if p.is_some() {
                return p;
            }
        }
        self.picture(w, (0, 0, g.width, g.height), max_w)
    }
    fn screens(&self) -> Vec<(Atom, String, (i16, i16, u16, u16))> {
        let monitors = self.c.randr_get_monitors(self.root, true).ok().and_then(|c| c.reply().ok()).map(|r| r.monitors).unwrap_or_default();
        monitors.iter().enumerate().map(|(i, m)| {
            let name = self.c.get_atom_name(m.name).ok().and_then(|c| c.reply().ok()).map(|r| String::from_utf8_lossy(&r.name).into_owned()).unwrap_or_default();
            (m.name, format!("Screen {} ({name})", i + 1), (m.x, m.y, m.width, m.height))
        }).collect()
    }
}

pub fn sources() -> Vec<Value> {
    let Some(x) = X::open() else { return Vec::new() };
    let mut out = Vec::new();
    for (id, name, area) in x.screens() {
        out.push(json!({ "id": format!("screen:{id}:0"), "name": name, "url": x.picture(x.root, area, 320).unwrap_or_default() }));
    }
    let windows: Vec<Window> = x.prop(x.root, "_NET_CLIENT_LIST").and_then(|r| r.value32().map(Iterator::collect)).unwrap_or_default();
    let hidden = x.atom("_NET_WM_STATE_SKIP_TASKBAR");
    for w in windows {
        if x.prop(w, "_NET_WM_STATE").and_then(|r| r.value32().map(|mut v| v.any(|a| Some(a) == hidden))) == Some(true) {
            continue; // panels, desktop icons
        }
        let Some(name) = x.title(w) else { continue };
        // minimized windows have no picture; they can still be picked
        out.push(json!({ "id": format!("window:{w}:0"), "name": name, "url": x.window_picture(w, 320).unwrap_or_default() }));
    }
    *OFFERED.lock().unwrap() = out.iter().filter_map(|v| v["id"].as_str().map(String::from)).collect();
    out
}

pub fn offered(id: &str) -> bool {
    OFFERED.lock().unwrap().iter().any(|o| o == id)
}
pub fn picker_closed() {
    OFFERED.lock().unwrap().clear();
}

pub fn large_picture(id: &str) -> Option<String> {
    if !offered(id) {
        return None;
    }
    let x = X::open()?;
    let n: u32 = id.split(':').nth(1)?.parse().ok()?;
    if id.starts_with("screen:") {
        let (_, _, area) = x.screens().into_iter().find(|s| s.0 == n)?;
        x.picture(x.root, area, 1280)
    } else {
        x.window_picture(n, 1280)
    }
}

/// Makes the taskbar button blink (or stop).
pub fn attention(window: u32, on: bool) {
    let Some(x) = X::open() else { return };
    let (Some(state), Some(att)) = (x.atom("_NET_WM_STATE"), x.atom("_NET_WM_STATE_DEMANDS_ATTENTION")) else { return };
    let e = ClientMessageEvent::new(32, window, state, [u32::from(on), att, 0, 1, 0]);
    let _ = x.c.send_event(false, x.root, EventMask::SUBSTRUCTURE_REDIRECT | EventMask::SUBSTRUCTURE_NOTIFY, e);
    let _ = x.c.flush();
}
