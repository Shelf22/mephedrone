//! The lock PIN: how it's stored, checked and slowed down.
use crate::stretch::Stretch;

pub const ROUNDS: u32 = 200_000;

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}
fn with_salt(pin: &str, salt: &str) -> String {
    format!("{salt}:{}", hex(&Stretch::new(pin, salt.as_bytes(), ROUNDS).finish()))
}
/// "salt:hash" for storing. The salt has to be random.
pub fn hash(pin: &str, salt: [u8; 16]) -> String {
    with_salt(pin, &hex(&salt))
}
pub fn is_hash(text: &str) -> bool {
    let hex = |s: &str, n| s.len() == n && s.bytes().all(|b| b.is_ascii_hexdigit());
    text.split_once(':').is_some_and(|(s, h)| hex(s, 32) && hex(h, 64))
}
pub fn matches(pin: &str, stored: &str) -> bool {
    is_hash(stored) && with_salt(pin, &stored[..32]) == stored
}
/// Milliseconds after this many wrong tries in a row: three are free, then 30 s, 60 s, 120 s… up to 5 minutes for each.
pub fn wait_after(fails: u32) -> u32 {
    if fails > 3 { (30_000 << (fails - 4).min(4)).min(300_000) } else { 0 }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn same_as_the_browser() {
        // made with WebCrypto by tools/vault-vectors.mjs
        let stored = "00112233445566778899aabbccddeeff:6526e98abc7dda75be79392a921f3787af8f43b8659cb2dbe5e90fa194d4514c";
        assert_eq!(hash("1234", [0x00, 0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88, 0x99, 0xaa, 0xbb, 0xcc, 0xdd, 0xee, 0xff]), stored);
        assert!(matches("1234", stored) && !matches("1235", stored) && !matches("", "") && !matches("x", "é:é"));
    }
    #[test]
    fn waits() {
        assert_eq!([1, 3, 4, 5, 6, 7, 8, 60].map(wait_after), [0, 0, 30_000, 60_000, 120_000, 240_000, 300_000, 300_000]);
    }
}
