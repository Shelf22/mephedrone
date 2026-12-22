//! Chat keys and the lock PIN. They live here and in one private file; the page can use them, never read them.
//! Same formats as src/plugins/mephPrivacy (and the web reader): AES-256-GCM, key = PBKDF2-SHA256 of the passphrase.
use crate::store::{object, paths, write_safely};
use aes_gcm::aead::{Aead, AeadCore, OsRng, rand_core::RngCore};
use aes_gcm::{Aes256Gcm, KeyInit, Nonce};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as B64};
use serde_json::{Value, json};
use sha2::Sha256;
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

fn stretch(secret: &str, salt: &[u8], rounds: u32) -> [u8; 32] {
    pbkdf2::pbkdf2_hmac_array::<Sha256, 32>(secret.as_bytes(), salt, rounds)
}

// ---------- chats ----------

fn valid(chat: &str) -> Result<&str, String> {
    let ok = (5..=25).contains(&chat.len()) && chat.bytes().all(|b| b.is_ascii_digit());
    ok.then_some(chat).ok_or_else(|| "bad chat".into())
}
fn chat_key(chat: &str, passphrase: &str) -> [u8; 32] {
    stretch(passphrase, format!("mephedrone-e2e-v2:{chat}").as_bytes(), 250_000)
}
fn cipher(chat: &str) -> Option<Aes256Gcm> {
    let key = B64.decode(data()["chats"][chat]["key"].as_str()?).ok()?;
    Aes256Gcm::new_from_slice(&key).ok()
}

/// { chat: { on } }, without the keys
pub fn chats() -> Value {
    object(&data()["chats"]).into_iter().map(|(id, c)| (id, json!({ "on": c["on"] == true }))).collect::<serde_json::Map<_, _>>().into()
}
pub fn set_passphrase(chat: &str, passphrase: &str) -> Result<(), String> {
    let key = B64.encode(chat_key(valid(chat)?, passphrase));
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
            let good = c["key"].as_str().and_then(|k| B64.decode(k).ok()).is_some_and(|k| k.len() == 32);
            if good && valid(&id).is_ok() && v["chats"].get(&id).is_none() {
                v["chats"][id] = json!({ "key": c["key"], "on": c["on"] == true });
            }
        }
    })
}
/// base64url(12-byte nonce ‖ ciphertext + tag)
pub fn seal(chat: &str, text: &str) -> Result<String, String> {
    let nonce = Aes256Gcm::generate_nonce(&mut OsRng);
    let sealed = cipher(chat).ok_or("No key for this chat")?.encrypt(&nonce, text.as_bytes()).map_err(|_| "Couldn't encrypt")?;
    Ok(B64.encode([&nonce[..], &sealed].concat()))
}
/// Nothing if there is no key, it's the wrong one, or someone changed the message.
pub fn open(chat: &str, body: &str) -> Option<String> {
    let raw = B64.decode(body).ok()?;
    let (nonce, sealed) = raw.split_at_checked(12)?;
    let plain = cipher(chat)?.decrypt(Nonce::from_slice(nonce), sealed).ok()?;
    Some(String::from_utf8_lossy(&plain).into_owned())
}

// ---------- lock ----------

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}
fn pin_hash(pin: &str, salt: &str) -> String {
    format!("{salt}:{}", hex(&stretch(pin, salt.as_bytes(), 200_000)))
}
fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}
/// Three free tries, then 30 s, 60 s, 120 s… up to 5 minutes for each.
fn wait_after(fails: u64) -> u64 {
    if fails > 3 { (30_000u64 << (fails - 4).min(4)).min(300_000) } else { 0 }
}

/// An empty PIN takes the lock off.
pub fn set_pin(pin: &str) -> Result<(), String> {
    let mut salt = [0; 16];
    OsRng.fill_bytes(&mut salt);
    let hash = if pin.is_empty() { Value::Null } else { pin_hash(pin, &hex(&salt)).into() };
    change(|v| {
        v["pin"] = hash;
        v["fails"] = 0.into();
        v["until"] = 0.into();
    })
}
/// The "salt:hash" from before this vault existed.
pub fn import_pin(old: &str) -> Result<(), String> {
    let good = old.split_once(':').is_some_and(|(s, h)| s.len() == 32 && h.len() == 64);
    if !good { return Err("bad PIN".into()) }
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
    let wait = wait_after(fails + 1);
    change(|v| {
        v["fails"] = (fails + 1).into();
        v["until"] = (now() + wait).into();
    })?;
    let ok = pin_hash(pin, hash.split(':').next().unwrap_or_default()) == hash;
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
    fn same_as_the_browser() {
        // made with WebCrypto by tools/vault-vectors.mjs
        assert_eq!(B64.encode(chat_key("123456789012345678", "correct horse battery")), "fRnWsiTknPkAuTsI0hSAdhmohklBY8RqhsfAwD3tL7Y");
        assert_eq!(pin_hash("1234", "00112233445566778899aabbccddeeff"), "00112233445566778899aabbccddeeff:6526e98abc7dda75be79392a921f3787af8f43b8659cb2dbe5e90fa194d4514c");
    }
    #[test]
    fn waits() {
        assert_eq!([1, 3, 4, 5, 6, 7, 8, 60].map(wait_after), [0, 0, 30_000, 60_000, 120_000, 240_000, 300_000, 300_000]);
    }
    #[test]
    fn chat_names() {
        assert!(valid("123456789012345678").is_ok() && valid("../x").is_err() && valid("").is_err());
    }
}
