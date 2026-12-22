//! PBKDF2-HMAC-SHA256 for one 32-byte key, in slices: a caller that must not block does a bit at a time.
use hmac::{Hmac, Mac};
use sha2::Sha256;

pub struct Stretch {
    mac: Hmac<Sha256>,
    last: [u8; 32],
    sum: [u8; 32],
    left: u32,
}

impl Stretch {
    pub fn new(secret: &str, salt: &[u8], rounds: u32) -> Self {
        let mac = Hmac::<Sha256>::new_from_slice(secret.as_bytes()).expect("HMAC takes any key length");
        let first: [u8; 32] = mac.clone().chain_update(salt).chain_update(1u32.to_be_bytes()).finalize().into_bytes().into();
        Self { mac, last: first, sum: first, left: rounds.saturating_sub(1) }
    }

    /// Does up to `rounds` more; the key once all are done.
    pub fn run(&mut self, rounds: u32) -> Option<[u8; 32]> {
        for _ in 0..rounds.min(self.left) {
            self.last = self.mac.clone().chain_update(self.last).finalize().into_bytes().into();
            self.sum.iter_mut().zip(self.last).for_each(|(s, l)| *s ^= l);
        }
        self.left = self.left.saturating_sub(rounds);
        (self.left == 0).then_some(self.sum)
    }

    pub fn finish(mut self) -> [u8; 32] {
        self.run(u32::MAX).expect("no rounds left")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn slices_give_the_same_key() {
        let whole = Stretch::new("pass", b"salt", 1000).finish();
        let mut s = Stretch::new("pass", b"salt", 1000);
        let sliced = std::iter::repeat_with(|| s.run(7)).flatten().next().unwrap();
        assert_eq!(whole, sliced);
    }
    #[test]
    fn known_answer() {
        // RFC 7914, section 11: PBKDF2-HMAC-SHA-256 "passwd", "salt", 1 round, first 32 bytes
        let hex: String = Stretch::new("passwd", b"salt", 1).finish().iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(hex, "55ac046e56e3089fec1691c22544b605f94185216dde0465e68b9d57c20dacbc");
    }
}
