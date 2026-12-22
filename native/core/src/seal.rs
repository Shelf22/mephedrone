//! Encrypted messages: AES-256-GCM with a key made from a shared passphrase and the chat's ID.
//!
//! In Discord: `🔒 Encrypted message ([MEPHEDRONE]). Read it: <https://…/r#c=<chat>&m=<body>>`, short `🔒meph2:<body>`,
//! where body = base64url(12-byte nonce ‖ ciphertext + tag). No forward secrecy: the passphrase opens old messages too.
use crate::stretch::Stretch;
use aes_gcm::aead::Aead;
use aes_gcm::{Aes256Gcm, KeyInit, Nonce};
use hmac::{Hmac, Mac};
use sha2::Sha256;
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as B64};

pub type Key = [u8; 32];
pub const ROUNDS: u32 = 250_000;
pub const MIN_PASSPHRASE: usize = 12;
/// Bytes, not characters: emoji and non-Latin letters take more room once sealed. With the reader link this is
/// still under Discord's 2000 characters.
pub const MAX_PLAIN: usize = 1350;
const SHORT: &str = "🔒meph2:";
const LEAD: &str = "🔒 Encrypted message ([MEPHEDRONE]). Read it: ";
const MIN_BODY: usize = 24;

/// The page that lets friends without [MEPHEDRONE] read a message
pub const READER: &str = "https://shelf22.github.io/mephedrone/r";

pub fn is_chat(id: &str) -> bool {
    (5..=25).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_digit())
}

/// The key for a chat, still to be worked out: `finish()` it, or `run()` it in slices.
pub fn key(chat: &str, passphrase: &str) -> Stretch {
    Stretch::new(passphrase, format!("mephedrone-e2e-v2:{chat}").as_bytes(), ROUNDS)
}
pub fn key_text(key: &Key) -> String {
    B64.encode(key)
}
pub fn key_from(text: &str) -> Option<Key> {
    B64.decode(text).ok()?.try_into().ok()
}

/// A nonce for places without random numbers: a keyed hash of everything that makes this message this one.
/// The same nonce only ever comes back for the same text, which then gives the same sealed text.
pub fn nonce(key: &Key, millis: u64, count: u64, text: &str) -> [u8; 12] {
    let mut mac = <Hmac<Sha256> as Mac>::new_from_slice(key).expect("HMAC takes any key length");
    for part in [b"mephedrone-nonce", &millis.to_be_bytes()[..], &count.to_be_bytes(), text.as_bytes()] {
        mac.update(part);
    }
    mac.finalize().into_bytes()[..12].try_into().expect("32 bytes")
}
/// The nonce has to be different every time: random, or from `nonce`.
pub fn seal(key: &Key, nonce: [u8; 12], text: &str) -> Option<String> {
    let sealed = Aes256Gcm::new(key.into()).encrypt(Nonce::from_slice(&nonce), text.as_bytes()).ok()?;
    Some(B64.encode([&nonce[..], &sealed].concat()))
}
/// Nothing if the key is wrong or someone changed the message.
pub fn open(key: &Key, body: &str) -> Option<String> {
    let raw = B64.decode(body).ok()?;
    let (nonce, sealed) = raw.split_at_checked(12)?;
    let plain = Aes256Gcm::new(key.into()).decrypt(Nonce::from_slice(nonce), sealed).ok()?;
    Some(String::from_utf8_lossy(&plain).into_owned())
}

/// What goes into Discord. `reader`: address of the page that lets friends without [MEPHEDRONE] read it.
pub fn wrap(chat: &str, body: &str, reader: Option<&str>) -> String {
    match reader {
        Some(r) => format!("{LEAD}<{r}#c={chat}&m={body}>"),
        None => format!("{SHORT}{body}"),
    }
}

fn body_at(text: &str) -> Option<(&str, &str)> {
    let end = text.bytes().position(|b| !(b.is_ascii_alphanumeric() || b == b'-' || b == b'_')).unwrap_or(text.len());
    (end >= MIN_BODY).then(|| text.split_at(end))
}
/// `…/r#c=123456&m=` before a body
fn is_reader_link(before: &str) -> bool {
    let Some((page, chat)) = before.strip_suffix("&m=").and_then(|b| b.rsplit_once("#c=")) else { return false };
    is_chat(chat) && (page.ends_with("/r") || page.ends_with("/r.html"))
}

/// The sealed part anywhere in a message
pub fn body(text: &str) -> Option<&str> {
    let short = text.find(SHORT).and_then(|at| Some((at, body_at(&text[at + SHORT.len()..])?.0)));
    let link = text.match_indices("&m=").find_map(|(at, m)| {
        let start = at + m.len();
        is_reader_link(&text[..start]).then(|| body_at(&text[start..])).flatten().map(|b| (at, b.0))
    });
    short.into_iter().chain(link).min_by_key(|x| x.0).map(|x| x.1)
}

/// Whether the WHOLE text is one of ours. An old sealed message with a reply typed behind it is not.
pub fn is_sealed(text: &str) -> bool {
    let text = text.trim();
    if let Some(b) = text.strip_prefix(SHORT) {
        return body_at(b).is_some_and(|b| b.1.is_empty());
    }
    let Some(link) = text.strip_prefix(LEAD).and_then(|t| t.strip_prefix("<https://")?.strip_suffix('>')) else { return false };
    let Some((before, b)) = link.split_once("&m=") else { return false };
    let clean = !link.chars().any(|c| c.is_whitespace() || c == '<' || c == '>') && link.matches('#').count() == 1;
    clean && is_reader_link(&format!("{before}&m=")) && body_at(b).is_some_and(|b| b.1.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;
    const CHAT: &str = "123456789012345678";
    fn k() -> Key {
        [7; 32]
    }
    #[test]
    fn same_key_as_the_browser() {
        // made with WebCrypto by tools/vault-vectors.mjs
        assert_eq!(key_text(&key(CHAT, "correct horse battery").finish()), "fRnWsiTknPkAuTsI0hSAdhmohklBY8RqhsfAwD3tL7Y");
    }
    #[test]
    fn there_and_back() {
        for text in ["", "héllo 🐦", &"x".repeat(MAX_PLAIN), &"€".repeat(MAX_PLAIN / 3)] {
            for reader in [None, Some(READER)] {
                let m = wrap(CHAT, &seal(&k(), [1; 12], text).unwrap(), reader);
                assert!(is_sealed(&m) && is_sealed(&format!(" {m}\n")), "{m}");
                assert_eq!(open(&k(), body(&m).unwrap()).as_deref(), Some(text));
                assert!(m.encode_utf16().count() <= 2000);
            }
        }
    }
    #[test]
    fn nonces_differ() {
        let all = [nonce(&k(), 1, 1, "a"), nonce(&k(), 1, 2, "a"), nonce(&k(), 2, 1, "a"), nonce(&k(), 1, 1, "b"), nonce(&[8; 32], 1, 1, "a")];
        for (i, a) in all.iter().enumerate() {
            assert!(!all[..i].contains(a));
        }
    }
    #[test]
    fn refuses() {
        let b = seal(&k(), [1; 12], "hi there").unwrap();
        assert_eq!(open(&[8; 32], &b), None);
        assert_eq!(open(&k(), &format!("B{}", &b[1..])), None);
        assert_eq!((open(&k(), ""), open(&k(), "é"), open(&k(), "AAAA")), (None, None, None));
    }
    #[test]
    fn half_sealed_is_not_sealed() {
        let m = wrap(CHAT, &seal(&k(), [1; 12], "hi there").unwrap(), Some(READER));
        let short = wrap(CHAT, &seal(&k(), [1; 12], "hi there").unwrap(), None);
        for no in [format!("{m} and my reply"), format!("oh {m}"), format!("{short} secret"), LEAD.into(), SHORT.into(), m.replace(CHAT, "../x"), m.replace("/r#", "/evil#"), String::new()] {
            assert!(!is_sealed(&no), "{no}");
        }
        assert!(body(&format!("oh {m} yes")).is_some());
        assert!(body("https://x.com/a?b=1&m=aaaaaaaaaaaaaaaaaaaaaaaaaaaaaa").is_none());
    }
}
