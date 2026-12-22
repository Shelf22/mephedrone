//! Sound for screen shares: a virtual microphone "vencord-screen-share" (the name the page looks for)
//! that the chosen programs are wired into with PipeWire.
use crate::store;
use serde_json::{Map, Value, json};
use std::collections::{HashMap, HashSet};
use std::io::Write;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const NAME: &str = "vencord-screen-share";

struct Share {
    /// pw-cli holds the microphone: when it ends, the microphone is gone
    holder: Child,
    unmuted: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
}
static SHARE: Mutex<Option<Share>> = Mutex::new(None);

fn dump() -> Vec<Value> {
    let out = Command::new("pw-dump").stdin(Stdio::null()).stderr(Stdio::null()).output();
    out.ok().and_then(|o| serde_json::from_slice(&o.stdout).ok()).unwrap_or_default()
}

fn props(o: &Value) -> Map<String, Value> {
    store::object(&o["info"]["props"])
}
fn text(v: &Value) -> String {
    v.as_str().map_or_else(|| v.to_string(), str::to_owned)
}
fn is(o: &Value, kind: &str) -> bool {
    o["type"].as_str().is_some_and(|t| t.ends_with(kind))
}

/// Our own sound (the voices in the call) must never go into the share: viewers would hear themselves.
fn ours(p: &Map<String, Value>) -> bool {
    let me = std::env::current_exe().ok();
    p.get("application.process.id").map(text).and_then(|pid| std::fs::read_link(format!("/proc/{pid}/exe")).ok()).is_some_and(|e| Some(e) == me)
}

fn players(objects: &[Value]) -> Vec<(u64, Map<String, Value>)> {
    objects.iter().filter(|o| is(o, ":Node"))
        .map(|o| (o["id"].as_u64().unwrap_or(0), props(o)))
        .filter(|(_, p)| p.get("media.class").and_then(Value::as_str) == Some("Stream/Output/Audio") && !ours(p))
        .collect()
}

pub fn list() -> Value {
    let objects = dump();
    if objects.is_empty() {
        return json!({ "ok": false, "isGlibCxxOutdated": false });
    }
    let every = store::app().lock().pointer("/audio/granularSelect") == Some(&json!(true));
    let mut seen = HashSet::new();
    let targets: Vec<Value> = players(&objects).into_iter()
        .filter(|(_, p)| every || seen.insert((p.get("application.name").map(text), p.get("node.name").map(text))))
        .map(|(_, p)| p.into_iter().map(|(k, v)| (k, json!(text(&v)))).collect())
        .collect();
    json!({ "ok": true, "targets": targets, "hasPipewirePulse": true })
}

fn matches(rule: &Value, p: &Map<String, Value>) -> bool {
    rule.as_object().is_some_and(|r| !r.is_empty() && r.iter().all(|(k, v)| p.get(k).map(text) == Some(text(v))))
}

/// Pairs of ports (from, to) that are missing.
fn wanted(objects: &[Value], wire: &dyn Fn(&Map<String, Value>) -> bool) -> Vec<(u64, u64)> {
    let mic = objects.iter().find(|o| is(o, ":Node") && o["info"]["props"]["node.name"] == NAME).and_then(|o| o["id"].as_u64());
    let Some(mic) = mic else { return Vec::new() };
    let mut ports: HashMap<(u64, bool), Vec<(u64, String)>> = HashMap::new();
    for o in objects.iter().filter(|o| is(o, ":Port")) {
        let p = &o["info"]["props"];
        if let (Some(id), Some(node)) = (o["id"].as_u64(), p["node.id"].as_u64()) {
            ports.entry((node, o["info"]["direction"] == "output")).or_default().push((id, text(&p["audio.channel"])));
        }
    }
    let have: HashSet<(u64, u64)> = objects.iter().filter(|o| is(o, ":Link"))
        .filter_map(|o| Some((o["info"]["output-port-id"].as_u64()?, o["info"]["input-port-id"].as_u64()?))).collect();
    let empty = Vec::new();
    let into = ports.get(&(mic, false)).unwrap_or(&empty);
    let mut out = Vec::new();
    for (node, _) in players(objects).iter().filter(|(_, p)| wire(p)) {
        for (from, channel) in ports.get(&(*node, true)).unwrap_or(&empty) {
            let side = match channel.as_str() {
                "FL" | "RL" | "SL" => "FL",
                "FR" | "RR" | "SR" => "FR",
                _ => "", // mono and centre go to both
            };
            out.extend(into.iter().filter(|(_, c)| side.is_empty() || c == side).map(|(to, _)| (*from, *to)).filter(|l| !have.contains(l)));
        }
    }
    out
}

/// `only`: share just these programs. Otherwise everything except `not`.
pub fn start(only: Option<Vec<Value>>, not: Vec<Value>) -> Result<(), String> {
    stop();
    let mut holder = Command::new("pw-cli").stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null()).spawn()
        .map_err(|e| format!("PipeWire's pw-cli is needed to share sound: {e}"))?;
    let node = format!("create-node adapter {{ factory.name=support.null-audio-sink node.name={NAME} node.description={NAME} media.class=Audio/Source/Virtual audio.position=[ FL FR ] monitor.channel-volumes=true }}\n");
    let sent = holder.stdin.as_mut().is_some_and(|i| i.write_all(node.as_bytes()).is_ok());
    let (stop, unmuted) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicBool::new(false)));
    let (s, u) = (stop.clone(), unmuted.clone());
    *SHARE.lock().unwrap() = Some(Share { holder, unmuted, stop });
    // the page looks for the microphone right after this returns
    let there = sent && (0..20).any(|_| {
        std::thread::sleep(Duration::from_millis(100));
        dump().iter().any(|o| is(o, ":Node") && o["info"]["props"]["node.name"] == NAME)
    });
    if !there {
        self::stop();
        return Err("PipeWire didn't create the virtual microphone".into());
    }
    std::thread::spawn(move || {
        let wire = |p: &Map<String, Value>| match &only {
            Some(list) => list.iter().any(|r| matches(r, p)),
            None => !not.iter().any(|r| matches(r, p)),
        };
        // programs make a new sound stream for every song or video, so keep looking
        while !s.load(Ordering::Relaxed) {
            if u.load(Ordering::Relaxed) {
                for (from, to) in wanted(&dump(), &wire) {
                    let _ = Command::new("pw-link").args([from.to_string(), to.to_string()]).stdout(Stdio::null()).stderr(Stdio::null()).status();
                }
                std::thread::sleep(Duration::from_secs(1));
            } else {
                std::thread::sleep(Duration::from_millis(50));
            }
        }
    });
    Ok(())
}

pub fn unmute() {
    if let Some(s) = &*SHARE.lock().unwrap() {
        s.unmuted.store(true, Ordering::Relaxed);
    }
}

pub fn stop() {
    if let Some(mut s) = SHARE.lock().unwrap().take() {
        s.stop.store(true, Ordering::Relaxed);
        let _ = s.holder.kill();
        let _ = s.holder.wait();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn world() -> Vec<Value> {
        let node = |id: u64, name: &str, class: &str| json!({"id": id, "type": "PipeWire:Interface:Node", "info": {"props": {"node.name": name, "application.name": name, "media.class": class}}});
        let port = |id: u64, node: u64, dir: &str, ch: &str| json!({"id": id, "type": "PipeWire:Interface:Port", "info": {"direction": dir, "props": {"node.id": node, "audio.channel": ch}}});
        vec![node(1, NAME, "Audio/Source/Virtual"), port(10, 1, "input", "FL"), port(11, 1, "input", "FR"),
            node(2, "game", "Stream/Output/Audio"), port(20, 2, "output", "FL"), port(21, 2, "output", "FR"),
            node(3, "music", "Stream/Output/Audio"), port(30, 3, "output", "MONO"),
            json!({"id": 99, "type": "PipeWire:Interface:Link", "info": {"output-port-id": 20, "input-port-id": 10}})]
    }
    #[test]
    fn wires() {
        assert_eq!(wanted(&world(), &|p| matches(&json!({"node.name": "game"}), p)), [(21, 11)]);
        assert_eq!(wanted(&world(), &|p| !matches(&json!({"node.name": "game"}), p)), [(30, 10), (30, 11)]);
        assert!(!matches(&json!({}), &Map::new()));
    }
}
