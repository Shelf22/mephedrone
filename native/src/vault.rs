//! Chat keys and the lock PIN. They live here and in one private file; the page can use them, never read them.
//! The encryption itself is in native/core, shared with the Discord Phoenix plugin.
use crate::store::{object, paths, write_safely};
use meph_core::{pin, seal as sealing};
use serde_json::{Value, json};
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

fn data() -> MutexGuard<'static, Value> {
    static V: OnceLock<Mutex<Value>> = OnceLock::new();
    V.get_or_init(|| {
        let file = paths().data.join("vault.json");
        let v = match std::fs::read(&file) {
            Ok(b) => serde_json::from_slice(&b).unwrap_or_else(|_| {
                // losing keys means losing messages: keep the damaged file
                let _ = std::fs::rename(&file, file.with_extension("broken.json"));
                json!({})
            }),
            Err(_) => json!({}),
        };
        Mutex::new(Value::Object(object(&v)))
    })
    .lock()
    .unwrap_or_else(|e| e.into_inner())
}
/// Changes are only kept if they reached the disk.
fn change(f: impl FnOnce(&mut Value)) -> Result<(), String> {
    let mut d = data();
    let mut new = d.clone();
    f(&mut new);
    write_safely(&paths().data.join("vault.json"), new.to_string().as_bytes()).map_err(|e| format!("Couldn't save: {e}"))?;
    *d = new;
    Ok(())
}

fn random<const N: usize>() -> Result<[u8; N], String> {
    let mut b = [0; N];
    getrandom::fill(&mut b).map_err(|e| format!("No random numbers: {e}"))?;
    Ok(b)
}

// ---------- chats ----------

fn valid(chat: &str) -> Result<&str, String> {
    sealing::is_chat(chat).then_some(chat).ok_or_else(|| "bad chat".into())
}
fn key(chat: &str) -> Option<sealing::Key> {
    sealing::key_from(data()["chats"][chat]["key"].as_str()?)
}

/// { chat: { on } }, without the keys
pub fn chats() -> Value {
    object(&data()["chats"]).into_iter().map(|(id, c)| (id, json!({ "on": c["on"] == true }))).collect::<serde_json::Map<_, _>>().into()
}
pub fn set_passphrase(chat: &str, passphrase: &str) -> Result<(), String> {
    let key = sealing::key_text(&sealing::key(valid(chat)?, passphrase).finish());
    change(|v| v["chats"][chat] = json!({ "key": key, "on": true }))
}
pub fn set_on(chat: &str, on: bool) -> Result<(), String> {
    change(|v| {
        if let Some(c) = v["chats"].get_mut(chat) {
            c["on"] = on.into();
        }
    })
}
pub fn forget(chat: &str) -> Result<(), String> {
    change(|v| {
        if let Some(c) = v["chats"].as_object_mut() {
            c.shift_remove(chat);
        }
    })
}
/// Keys from before this vault existed. One we already have stays.
pub fn import(old: &Value) -> Result<(), String> {
    change(|v| {
        for (id, c) in object(old) {
            let good = c["key"].as_str().and_then(sealing::key_from).is_some();
            if good && valid(&id).is_ok() && v["chats"].get(&id).is_none() {
                v["chats"][id] = json!({ "key": c["key"], "on": c["on"] == true });
            }
        }
    })
}
pub fn seal(chat: &str, text: &str) -> Result<String, String> {
    sealing::seal(&key(chat).ok_or("No key for this chat")?, random()?, text).ok_or_else(|| "Couldn't encrypt".into())
}
/// Nothing if there is no key, it's the wrong one, or someone changed the message.
pub fn open(chat: &str, body: &str) -> Option<String> {
    sealing::open(&key(chat)?, body)
}

// ---------- lock ----------

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}
/// An empty PIN takes the lock off.
pub fn set_pin(pin: &str) -> Result<(), String> {
    let hash = if pin.is_empty() { Value::Null } else { pin::hash(pin, random()?).into() };
    change(|v| {
        v["pin"] = hash;
        v["fails"] = 0.into();
        v["until"] = 0.into();
    })
}
/// The "salt:hash" from before this vault existed.
pub fn import_pin(old: &str) -> Result<(), String> {
    if !pin::is_hash(old) { return Err("bad PIN".into()) }
    change(|v| if v["pin"].is_null() { v["pin"] = old.into() })
}
/// { ok, wait: ms }
pub fn check_pin(pin: &str) -> Result<Value, String> {
    // one at a time, or many tries at once would all count as the first
    static ONE: Mutex<()> = Mutex::new(());
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let (hash, fails, until) = {
        let d = data();
        (d["pin"].as_str().map(String::from), d["fails"].as_u64().unwrap_or(0), d["until"].as_u64().unwrap_or(0))
    };
    let Some(hash) = hash else { return Ok(json!({ "ok": true, "wait": 0 })) };
    let left = until.saturating_sub(now());
    if left > 0 {
        return Ok(json!({ "ok": false, "wait": left, "early": true }));
    }
    // count first: closing the program during the check must not give a free try
    let wait = u64::from(pin::wait_after(u32::try_from(fails + 1).unwrap_or(u32::MAX)));
    change(|v| {
        v["fails"] = (fails + 1).into();
        v["until"] = (now() + wait).into();
    })?;
    let ok = pin::matches(pin, &hash);
    if ok {
        change(|v| {
            v["fails"] = 0.into();
            v["until"] = 0.into();
        })?;
    }
    Ok(json!({ "ok": ok, "wait": if ok { 0 } else { wait } }))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn chat_names() {
        assert!(valid("123456789012345678").is_ok() && valid("../x").is_err() && valid("").is_err());
    }
}
