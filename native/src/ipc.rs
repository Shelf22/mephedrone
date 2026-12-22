//! What the page may ask for. Runs on the UI thread; anything slow answers later from its own thread.
use crate::store::{self, paths, safe_join};
use crate::{audio, csp, engine, os, rpc, share, themes, tray, vault};
use serde_json::{Value, json};
use std::sync::atomic::{AtomicBool, Ordering};

type Answer = Result<Value, String>;

/// Whoever holds this owes the page an answer.
pub struct Reply(pub i32);
impl Reply {
    pub fn send(self, a: Answer) {
        engine::answer(self.0, a);
    }
    fn later(self, f: impl FnOnce() -> Answer + Send + 'static) {
        std::thread::spawn(move || self.send(f()));
    }
}

static IN_CALL: AtomicBool = AtomicBool::new(false);

fn strings(v: &Value) -> Vec<String> {
    v.as_array().into_iter().flatten().filter_map(|s| s.as_str().map(String::from)).collect()
}

pub fn handle(channel: &str, args: &Value, reply: Reply) {
    let owned = args.clone();
    let text = move |i: usize| owned[i].as_str().unwrap_or_default().to_owned();
    let list = |i: usize| args[i].as_array().cloned().unwrap_or_default();
    let done = Ok(Value::Null);
    let now: Answer = match channel {
        "client.set" => store::client().replace(args[0].clone()).map(|_| Value::Null).ok_or_else(|| "bad settings".into()),
        "app.set" => match store::app().replace(args[0].clone()) {
            Some(old) => {
                app_settings_changed(&old);
                done
            }
            None => Err("bad settings".into()),
        },
        "themes.list" => return reply.later(|| Ok(themes::list())),
        "themes.data" => {
            let name = text(0);
            let name = name.split("?v=").next().unwrap_or_default();
            safe_join(&paths().themes, name).ok_or("Unsafe path".to_owned())
                .and_then(|p| std::fs::read_to_string(p).map(Value::from).map_err(|e| e.to_string()))
        }
        "vault.passphrase" => return reply.later(move || vault::set_passphrase(&text(0), &text(1)).map(|_| Value::Null)),
        "vault.on" => vault::set_on(&text(0), args[1] == true).map(|_| Value::Null),
        "vault.forget" => vault::forget(&text(0)).map(|_| Value::Null),
        "vault.import" => vault::import(&args[0]).map(|_| Value::Null),
        "vault.seal" => vault::seal(&text(0), &text(1)).map(Value::from),
        "vault.open" => Ok(vault::open(&text(0), &text(1)).into()),
        "vault.chats" => Ok(vault::chats()),
        "pin.set" => return reply.later(move || vault::set_pin(&text(0)).map(|_| Value::Null)),
        "pin.import" => vault::import_pin(&text(0)).map(|_| Value::Null),
        "pin.check" => return reply.later(move || vault::check_pin(&text(0))),
        "css.get" => Ok(std::fs::read_to_string(&paths().quick_css).unwrap_or_default().into()),
        "css.set" => store::write_safely(&paths().quick_css, text(0).as_bytes()).map(|_| Value::Null).map_err(|e| e.to_string()),
        "css.editor" => {
            engine::open_css_editor();
            done
        }
        "open.css" => {
            let _ = std::fs::OpenOptions::new().create(true).append(true).open(&paths().quick_css);
            os::open_path(&paths().quick_css);
            done
        }
        "open.themes" => {
            os::open_path(&paths().themes);
            done
        }
        "open.settings" => {
            os::open_path(&paths().settings_dir);
            done
        }
        "open.link" => if os::open_external(&text(0)) { done } else { Err("Disallowed protocol.".into()) },
        "csp.allowed" => Ok(csp::is_domain_allowed(&text(0), &strings(&args[1])).into()),
        "csp.remove" => Ok(csp::remove_override(&text(0)).into()),
        "csp.request" => {
            let (urls, directives, caller) = (strings(&args[0]), strings(&args[1]), text(2));
            return reply.later(move || Ok(csp::request_override(&urls, &directives, &caller).into()));
        }
        "app.relaunch" => {
            engine::quit(true);
            done
        }
        "app.badge" => {
            let n = args[0].as_i64().unwrap_or(0);
            if !IN_CALL.load(Ordering::Relaxed) {
                tray::look(if n == 0 { "tray" } else { "trayUnread" });
            }
            tray::badge(n);
            done
        }
        "autostart" => os::set_autostart(args[0] == true).map(|_| Value::Null).map_err(|e| e.to_string()),
        "asset.choose" => return choose_asset(text(0), args.get(1) == Some(&Value::Null), reply),
        "spell.replace" => {
            engine::spell_replace(&text(0));
            done
        }
        "spell.add" => {
            engine::spell_add(&text(0));
            done
        }
        "win.focus" => {
            engine::show_main(false);
            done
        }
        "win.close" | "win.minimize" | "win.maximize" => {
            engine::window_action(&channel[4..], args[0].as_str());
            done
        }
        "win.flash" => {
            engine::flash(args[0] == true);
            done
        }
        "share.pick" => return pick_source(reply),
        "share.large" => {
            let id = text(0);
            return reply.later(move || Ok(share::large_picture(&id).into()));
        }
        "mic.list" => return reply.later(|| Ok(audio::list())),
        "mic.start" => {
            let only = list(0);
            return reply.later(move || audio::start(Some(only), Vec::new()).map(|_| Value::Null));
        }
        "mic.system" => {
            let not = list(0);
            return reply.later(move || audio::start(None, not).map(|_| Value::Null));
        }
        "mic.unmute" => {
            audio::unmute();
            done
        }
        "mic.stop" => return reply.later(|| {
            audio::stop();
            Ok(Value::Null)
        }),
        "tray.look" => {
            tray::look(&text(0));
            done
        }
        "tray.call" => {
            IN_CALL.store(args[0] == true, Ordering::Relaxed);
            done
        }
        "debug" => {
            engine::open_debug(&text(0));
            done
        }
        "rpc.ready" => return reply.later(|| {
            rpc::page_ready();
            Ok(Value::Null)
        }),
        "rpc.send" => {
            rpc::send(&text(0), &text(1));
            done
        }
        "rpc.close" => {
            rpc::close(&text(0), args[1].as_u64().unwrap_or(1000) as u16, &text(2));
            done
        }
        "command.reply" => {
            engine::command_answered(&text(0), if args[1] == true { Ok(args[2].clone()) } else { Err(args[2].to_string()) });
            done
        }
        _ => Err(format!("unknown: {channel}")),
    };
    reply.send(now);
}

fn app_settings_changed(old: &Value) {
    let new = store::app().lock().clone();
    let changed = |k: &str| old.get(k) != new.get(k);
    if changed("tray") {
        let on = new["tray"] == true;
        std::thread::spawn(move || tray::set(on));
    }
    if changed("arRPC") {
        let on = new["arRPC"] == true;
        std::thread::spawn(move || if on { rpc::start() } else { rpc::stop() });
    }
    if changed("autoStartMinimized") && os::autostart_on() {
        let _ = os::set_autostart(true);
    }
    if changed("staticTitle") || changed("webRTCIPHandlingPolicy") || changed("spellCheckLanguages") {
        engine::apply_preferences();
    }
}

fn pick_source(reply: Reply) {
    std::thread::spawn(move || {
        let wayland = share::wayland();
        // Wayland: our picker only asks for quality and sound, the desktop asks which window
        let screens = if wayland { vec![json!({ "id": "screen:-1:0", "name": "Screen", "url": "" })] } else { share::sources() };
        if screens.is_empty() {
            return reply.send(Err("no windows found".into()));
        }
        engine::command_with_answer("screenshare:picker", json!({ "screens": screens, "skipPicker": wayland }), move |a| {
            let id = a.ok().and_then(|v| v["id"].as_str().map(String::from));
            let id = id.filter(|i| wayland || share::offered(i));
            share::picker_closed();
            reply.send(Ok(id.into()));
        });
    });
}

fn choose_asset(name: String, reset: bool, reply: Reply) {
    if tray::asset(&name).is_none() {
        return reply.send(Err(format!("Invalid asset: {name}")));
    }
    let file = paths().assets.join(&name);
    if reset {
        let _ = std::fs::remove_file(file);
        tray::refresh();
        return reply.send(Ok("ok".into()));
    }
    engine::choose_picture(&format!("Select an image to use as {name}"), move |chosen| {
        reply.send(Ok(match chosen {
            None => "cancelled",
            Some(p) => {
                let ok = std::fs::create_dir_all(&paths().assets).and_then(|_| std::fs::copy(p, file)).is_ok();
                tray::refresh();
                if ok { "ok" } else { "failed" }
            }
        }.into()));
    });
}
