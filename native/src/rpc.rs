//! Rich Presence server: programs connect here the way they would to the official app.
use crate::{engine, games, store};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

const MAX: usize = 3 << 20;
const MAX_CONNECTIONS: usize = 100;

enum Out {
    Send(String),
    Close(u16, String),
}

#[derive(Default)]
struct Hub {
    next: AtomicU32,
    open: Mutex<HashMap<String, Sender<Out>>>,
    running: Mutex<Option<Running>>,
}
struct Running {
    stop: Arc<AtomicBool>,
    socket: Option<PathBuf>,
    games: games::Watcher,
}

fn hub() -> &'static Hub {
    static H: OnceLock<Hub> = OnceLock::new();
    H.get_or_init(Hub::default)
}

fn connect(transport: &str, client: Option<&str>, origin: Option<&str>) -> (String, Receiver<Out>) {
    let id = hub().next.fetch_add(1, Ordering::Relaxed).to_string();
    let (tx, rx) = channel();
    hub().open.lock().unwrap().insert(id.clone(), tx);
    engine::command("rpc:connect", json!({ "id": id, "transport": transport, "clientId": client, "origin": origin, "version": 1 }));
    (id, rx)
}

fn disconnect(id: &str) {
    hub().open.lock().unwrap().remove(id);
    engine::command("rpc:disconnect", json!(id));
}

pub fn send(id: &str, text: &str) {
    if let Some(tx) = hub().open.lock().unwrap().get(id) {
        let _ = tx.send(Out::Send(text.into()));
    }
}
pub fn close(id: &str, code: u16, why: &str) {
    if let Some(tx) = hub().open.lock().unwrap().get(id) {
        let _ = tx.send(Out::Close(code, why.into()));
    }
}

/// The page is ready for connections (also after a reload).
pub fn page_ready() {
    let running = hub().running.lock().unwrap();
    if let Some(r) = &*running {
        for tx in hub().open.lock().unwrap().values() {
            let _ = tx.send(Out::Close(1000, "Page reloaded".into()));
        }
        r.games.now.lock().unwrap().values().for_each(|g| game(g, true));
    } else {
        drop(running);
        if store::app().on("arRPC") {
            start();
        }
    }
}

fn game(g: &Value, running: bool) {
    engine::command("rpc:game", json!({ "game": g, "running": running }));
}

pub fn start() {
    let mut running = hub().running.lock().unwrap();
    if running.is_some() {
        return;
    }
    let stop = Arc::new(AtomicBool::new(false));
    let socket = listen_ipc(stop.clone());
    listen_web(stop.clone());
    *running = Some(Running { stop, socket, games: games::Watcher::start(game) });
}

pub fn stop() {
    if let Some(r) = hub().running.lock().unwrap().take() {
        r.stop.store(true, Ordering::Relaxed);
        for tx in hub().open.lock().unwrap().values() {
            let _ = tx.send(Out::Close(1000, "Server stopped".into()));
        }
        r.socket.iter().for_each(|p| _ = std::fs::remove_file(p));
        engine::command("rpc:reset", Value::Null);
    }
}

// ---- local programs: discord-ipc-N ----

fn frame(op: u32, text: &str) -> Vec<u8> {
    let mut f = Vec::with_capacity(8 + text.len());
    f.extend(op.to_le_bytes());
    f.extend((text.len() as u32).to_le_bytes());
    f.extend(text.as_bytes());
    f
}

/// Takes one whole frame off the buffer.
fn take_frame(buf: &mut Vec<u8>) -> Result<Option<(u32, Value)>, String> {
    if buf.len() < 8 {
        return Ok(None);
    }
    let n = |i: usize| u32::from_le_bytes(buf[i..i + 4].try_into().unwrap());
    let (op, size) = (n(0), n(4) as usize);
    if op > 4 || size > MAX {
        return Err("protocol error".into());
    }
    if buf.len() < 8 + size {
        return Ok(None);
    }
    let v = serde_json::from_slice(&buf[8..8 + size]).map_err(|e| e.to_string())?;
    buf.drain(..8 + size);
    Ok(Some((op, v)))
}

fn free_socket() -> Option<PathBuf> {
    let dir = ["XDG_RUNTIME_DIR", "TMPDIR", "TMP", "TEMP"].iter().find_map(std::env::var_os).map_or("/tmp".into(), PathBuf::from);
    (0..10).map(|i| dir.join(format!("discord-ipc-{i}"))).find(|p| {
        // only a refused connection proves that nobody listens there
        match UnixStream::connect(p) {
            Ok(_) => false,
            Err(e) if e.kind() == std::io::ErrorKind::ConnectionRefused => std::fs::remove_file(p).is_ok(),
            Err(e) => e.kind() == std::io::ErrorKind::NotFound,
        }
    })
}

fn listen_ipc(stop: Arc<AtomicBool>) -> Option<PathBuf> {
    let path = free_socket()?;
    let l = UnixListener::bind(&path).map_err(|e| eprintln!("[rpc] {e}")).ok()?;
    l.set_nonblocking(true).ok()?;
    eprintln!("[rpc] listening on {}", path.display());
    std::thread::spawn(move || {
        while !stop.load(Ordering::Relaxed) {
            match l.accept() {
                Ok((s, _)) if hub().open.lock().unwrap().len() < MAX_CONNECTIONS => _ = std::thread::spawn(move || ipc_client(s)),
                Ok(_) => {}
                Err(_) => std::thread::sleep(Duration::from_millis(500)),
            }
        }
    });
    Some(path)
}

fn ipc_client(mut s: UnixStream) {
    let _ = s.set_nonblocking(false);
    let _ = s.set_write_timeout(Some(Duration::from_secs(5)));
    let _ = s.set_read_timeout(Some(Duration::from_secs(10))); // time to say hello
    let bye = |s: &mut UnixStream, code: u16, why: &str| {
        let _ = s.write_all(&frame(2, &json!({ "code": code, "message": why }).to_string()));
        let _ = s.shutdown(Shutdown::Both);
    };
    let (mut buf, mut chunk) = (Vec::new(), [0u8; 16384]);
    let mut id: Option<String> = None;
    let end: (u16, String) = 'talk: loop {
        loop {
            match take_frame(&mut buf) {
                Err(e) => break 'talk (1003, e),
                Ok(None) => break,
                Ok(Some((0, hello))) => {
                    if id.is_some() {
                        break 'talk (1003, "already did handshake".into());
                    }
                    let v = hello["v"].as_f64().or_else(|| hello["v"].as_str()?.parse().ok());
                    if v != Some(1.0) {
                        break 'talk (4004, format!("Invalid Version: {}", hello["v"]));
                    }
                    let _ = s.set_read_timeout(None);
                    let (new, rx) = connect("ipc", hello["client_id"].as_str(), None);
                    let Ok(mut w) = s.try_clone() else { break 'talk (1006, String::new()) };
                    std::thread::spawn(move || {
                        for out in rx {
                            match out {
                                Out::Send(t) if w.write_all(&frame(1, &t)).is_ok() => {}
                                Out::Send(_) => break,
                                Out::Close(code, why) => {
                                    let _ = w.write_all(&frame(2, &json!({ "code": code, "message": why }).to_string()));
                                    break;
                                }
                            }
                        }
                        let _ = w.shutdown(Shutdown::Both);
                    });
                    id = Some(new);
                }
                Ok(Some((1, data))) => match &id {
                    Some(id) => engine::command("rpc:request", json!({ "id": id, "payload": data.to_string() })),
                    None => break 'talk (1003, "did not handshake".into()),
                },
                Ok(Some((2, _))) => break 'talk (1000, "client disconnect".into()),
                Ok(Some((3, data))) => _ = s.write_all(&frame(4, &data.to_string())),
                Ok(Some(_)) => {}
            }
        }
        match s.read(&mut chunk) {
            Ok(0) => break (1000, String::new()),
            Ok(n) => buf.extend(&chunk[..n]),
            Err(_) => break (1006, "Handshake timeout".into()),
        }
    };
    bye(&mut s, end.0, &end.1);
    if let Some(id) = id {
        disconnect(&id);
    }
}

// ---- web pages: ws://127.0.0.1:6463-6472 ----

fn listen_web(stop: Arc<AtomicBool>) {
    let Some(l) = (6463..=6472).find_map(|p| TcpListener::bind(("127.0.0.1", p)).ok()) else {
        return eprintln!("[rpc] no free port");
    };
    let _ = l.set_nonblocking(true);
    std::thread::spawn(move || {
        while !stop.load(Ordering::Relaxed) {
            match l.accept() {
                Ok((s, _)) if hub().open.lock().unwrap().len() < MAX_CONNECTIONS => _ = std::thread::spawn(move || web_client(s)),
                Ok(_) => {}
                Err(_) => std::thread::sleep(Duration::from_millis(500)),
            }
        }
    });
}

#[allow(clippy::result_large_err)]
fn web_client(s: TcpStream) {
    use tungstenite::handshake::server::{Request, Response};
    use tungstenite::protocol::{CloseFrame, WebSocketConfig, frame::coding::CloseCode};
    let _ = s.set_nonblocking(false);
    let _ = s.set_read_timeout(Some(Duration::from_secs(5)));
    let _ = s.set_write_timeout(Some(Duration::from_secs(5)));
    let (mut query, mut origin) = (String::new(), String::new());
    let look = |r: &Request, resp: Response| {
        query = r.uri().query().unwrap_or_default().to_owned();
        origin = r.headers().get("origin").and_then(|o| o.to_str().ok()).unwrap_or_default().to_owned();
        Ok(resp)
    };
    let config = WebSocketConfig::default().max_message_size(Some(MAX));
    let Ok(mut ws) = tungstenite::accept_hdr_with_config(s, look, Some(config)) else { return };
    let arg = |k: &str| url::form_urlencoded::parse(query.as_bytes()).find(|(a, _)| a == k).map(|(_, v)| v.into_owned());
    let close = |ws: &mut tungstenite::WebSocket<TcpStream>, code: u16, why: &str| {
        // 1006 and friends may not go over the wire
        let code = if (1004..=1006).contains(&code) { 1001 } else { code };
        let _ = ws.close(Some(CloseFrame { code: CloseCode::from(code), reason: why.chars().take(100).collect::<String>().into() }));
        let until = Instant::now() + Duration::from_secs(2);
        while Instant::now() < until && ws.read().is_ok() {}
    };
    if arg("encoding").is_some_and(|e| e != "json") {
        return close(&mut ws, 4005, "Invalid Encoding");
    }
    if arg("v").as_deref() != Some("1") {
        return close(&mut ws, 4004, "Invalid Version");
    }
    let (id, rx) = connect("ws", arg("client_id").as_deref(), Some(&origin));
    let _ = ws.get_ref().set_read_timeout(Some(Duration::from_millis(100)));
    'talk: loop {
        for out in rx.try_iter() {
            match out {
                Out::Send(ref t) if ws.send(t.clone().into()).is_ok() => {}
                Out::Send(_) => break 'talk,
                Out::Close(code, why) => {
                    close(&mut ws, code, &why);
                    break 'talk;
                }
            }
        }
        match ws.read() {
            Ok(m) if m.is_text() || m.is_binary() => match m.to_text().ok().and_then(|t| serde_json::from_str::<Value>(t).ok()) {
                Some(v) => engine::command("rpc:request", json!({ "id": id, "payload": v.to_string() })),
                None => {
                    close(&mut ws, 1003, "Payload not json");
                    break;
                }
            },
            Ok(_) => {}
            Err(tungstenite::Error::Io(e)) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => {}
            Err(_) => break,
        }
    }
    disconnect(&id);
}


#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn frames() {
        let mut b = frame(1, r#"{"a":1}"#);
        b.extend(&frame(3, "1")[..5]);
        assert_eq!(take_frame(&mut b).unwrap(), Some((1, json!({"a": 1}))));
        assert_eq!(take_frame(&mut b).unwrap(), None);
        assert!(take_frame(&mut frame(9, "{}")).is_err());
        let mut huge = 1u32.to_le_bytes().to_vec();
        huge.extend(u32::MAX.to_le_bytes());
        assert!(take_frame(&mut huge).is_err());
    }
}
