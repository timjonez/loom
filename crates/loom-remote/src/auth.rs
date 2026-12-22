use base64::Engine;
use rand::RngCore;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// How long a pairing code works.
pub const PAIRING_TTL: Duration = Duration::from_secs(5 * 60);
/// Wrong codes allowed before the current one is thrown away.
pub const PAIRING_MAX_FAILURES: u32 = 5;
/// Failed sign-ins allowed from one address per [`FAILURE_WINDOW`].
pub const MAX_FAILURES_PER_WINDOW: usize = 5;
pub const FAILURE_WINDOW: Duration = Duration::from_secs(60);

/// No 0/O/1/I/L, so it can be read aloud or typed by hand.
const CODE_ALPHABET: &[u8] = b"ABCDEFGHJKMNPQRSTUVWXYZ23456789";
const CODE_LEN: usize = 8;

/// A new random device token: 32 bytes, base64url.
pub fn new_token() -> String {
    let mut bytes = [0u8; 32];
    rand::rng().fill_bytes(&mut bytes);
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
}

pub fn hash_token(token: &str) -> String {
    hex::encode(Sha256::digest(token.as_bytes()))
}

fn new_code() -> String {
    let mut rng = rand::rng();
    (0..CODE_LEN)
        .map(|_| CODE_ALPHABET[(rng.next_u32() as usize) % CODE_ALPHABET.len()] as char)
        .collect()
}

/// Compares without stopping at the first difference.
fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

fn normalize_code(code: &str) -> String {
    code.chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| c.to_ascii_uppercase())
        .collect()
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairingOffer {
    pub code: String,
    /// Unix seconds.
    pub expires_at: i64,
}

struct ActiveCode {
    code: String,
    expires: Instant,
    expires_at: i64,
    failures: u32,
}

/// The one pairing code that's valid at a time. Each code works once.
#[derive(Default)]
pub struct Pairing {
    current: Mutex<Option<ActiveCode>>,
}

impl Pairing {
    pub fn new() -> Self {
        Self::default()
    }

    /// Replaces any current code with a new one.
    pub fn offer(&self) -> PairingOffer {
        let code = new_code();
        let expires_at = chrono::Utc::now().timestamp() + PAIRING_TTL.as_secs() as i64;
        *self.current.lock().expect("pairing lock") = Some(ActiveCode {
            code: code.clone(),
            expires: Instant::now() + PAIRING_TTL,
            expires_at,
            failures: 0,
        });
        PairingOffer { code, expires_at }
    }

    pub fn current(&self) -> Option<PairingOffer> {
        self.current_at(Instant::now())
    }

    fn current_at(&self, now: Instant) -> Option<PairingOffer> {
        let mut slot = self.current.lock().expect("pairing lock");
        if slot.as_ref().is_some_and(|c| now >= c.expires) {
            *slot = None;
        }
        slot.as_ref().map(|c| PairingOffer {
            code: c.code.clone(),
            expires_at: c.expires_at,
        })
    }

    pub fn cancel(&self) {
        *self.current.lock().expect("pairing lock") = None;
    }

    /// Uses up the code when it matches.
    pub fn redeem(&self, code: &str) -> bool {
        self.redeem_at(code, Instant::now())
    }

    fn redeem_at(&self, code: &str, now: Instant) -> bool {
        let mut slot = self.current.lock().expect("pairing lock");
        let Some(active) = slot.as_mut() else { return false };
        if now >= active.expires {
            *slot = None;
            return false;
        }
        if constant_time_eq(normalize_code(code).as_bytes(), active.code.as_bytes()) {
            *slot = None;
            return true;
        }
        active.failures += 1;
        if active.failures >= PAIRING_MAX_FAILURES {
            *slot = None;
        }
        false
    }
}

/// Turns away addresses with too many recent failed sign-ins.
#[derive(Default)]
pub struct FailureLimiter {
    failures: Mutex<HashMap<IpAddr, Vec<Instant>>>,
}

impl FailureLimiter {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_blocked(&self, ip: IpAddr) -> bool {
        self.is_blocked_at(ip, Instant::now())
    }

    fn is_blocked_at(&self, ip: IpAddr, now: Instant) -> bool {
        let mut map = self.failures.lock().expect("limiter lock");
        let Some(list) = map.get_mut(&ip) else { return false };
        list.retain(|t| now.duration_since(*t) < FAILURE_WINDOW);
        if list.is_empty() {
            map.remove(&ip);
            return false;
        }
        list.len() >= MAX_FAILURES_PER_WINDOW
    }

    pub fn record(&self, ip: IpAddr) {
        self.record_at(ip, Instant::now());
    }

    fn record_at(&self, ip: IpAddr, now: Instant) {
        self.failures
            .lock()
            .expect("limiter lock")
            .entry(ip)
            .or_default()
            .push(now);
    }
}

/// The `loom://pair` link shown as a QR code: where to connect, the
/// certificate fingerprint to pin, the one-time code and this machine's name.
pub fn pairing_uri(host: &str, port: u16, fingerprint: &str, code: &str, name: &str) -> String {
    format!(
        "loom://pair?h={}&p={port}&fp={fingerprint}&c={code}&n={}",
        percent_encode(host),
        percent_encode(name)
    )
}

fn percent_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~' | b':') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokens_are_random_and_hashes_are_stable() {
        let a = new_token();
        let b = new_token();
        assert_ne!(a, b);
        assert_eq!(a.len(), 43);
        assert_eq!(hash_token(&a), hash_token(&a));
        assert_ne!(hash_token(&a), hash_token(&b));
    }

    #[test]
    fn pairing_code_works_once() {
        let p = Pairing::new();
        let offer = p.offer();
        assert_eq!(offer.code.len(), CODE_LEN);
        assert_eq!(p.current(), Some(offer.clone()));
        let typed = format!("{}-{}", &offer.code[..4], offer.code[4..].to_lowercase());
        assert!(p.redeem(&typed), "dashes and case are ignored");
        assert!(!p.redeem(&offer.code));
        assert_eq!(p.current(), None);
    }

    #[test]
    fn pairing_code_expires() {
        let p = Pairing::new();
        let offer = p.offer();
        let later = Instant::now() + PAIRING_TTL + Duration::from_secs(1);
        assert_eq!(p.current_at(later), None);
        assert!(!p.redeem_at(&offer.code, later));
    }

    #[test]
    fn too_many_wrong_codes_burn_the_code() {
        let p = Pairing::new();
        let offer = p.offer();
        for _ in 0..PAIRING_MAX_FAILURES {
            assert!(!p.redeem("WRONGCOD"));
        }
        assert!(!p.redeem(&offer.code));
    }

    #[test]
    fn a_new_offer_replaces_the_old_code() {
        let p = Pairing::new();
        let first = p.offer();
        let second = p.offer();
        assert!(!p.redeem(&first.code) || first.code == second.code);
        p.cancel();
        assert!(!p.redeem(&second.code));
    }

    #[test]
    fn limiter_blocks_after_repeated_failures_then_forgets() {
        let l = FailureLimiter::new();
        let ip: IpAddr = "100.64.0.9".parse().unwrap();
        let now = Instant::now();
        for _ in 0..MAX_FAILURES_PER_WINDOW - 1 {
            l.record_at(ip, now);
        }
        assert!(!l.is_blocked_at(ip, now));
        l.record_at(ip, now);
        assert!(l.is_blocked_at(ip, now));
        assert!(!l.is_blocked_at("100.64.0.10".parse().unwrap(), now));
        assert!(!l.is_blocked_at(ip, now + FAILURE_WINDOW));
    }

    #[test]
    fn pairing_uri_escapes_the_name() {
        let uri = pairing_uri("100.64.0.1", 7520, "ab12", "ABCD2345", "tim's box");
        assert_eq!(
            uri,
            "loom://pair?h=100.64.0.1&p=7520&fp=ab12&c=ABCD2345&n=tim%27s%20box"
        );
    }
}
