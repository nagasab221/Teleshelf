//! The local passcode. With one, the secrets on this computer are locked with
//! it, so without it a shelf can't be opened here. They're locked a second
//! time with the recovery key: that, or an account that knows it, is the way
//! back in when the passcode is forgotten.

use crate::crypto::{self, Key, RecoveryKey};
use crate::home::Secrets;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as B64;
use serde::{Deserialize, Serialize};
use zeroize::{Zeroize, Zeroizing};

/// A passcode that's set, as a key.
#[derive(Clone, PartialEq, Eq)]
pub struct Lock {
    salt: [u8; 16],
    key: [u8; 32],
}

impl Drop for Lock {
    fn drop(&mut self) {
        self.key.zeroize();
    }
}

impl Lock {
    /// Slow on purpose: not for the window's thread.
    pub fn new(code: &str) -> Lock {
        Lock::with(code, crypto::random())
    }
    fn with(code: &str, salt: [u8; 16]) -> Lock {
        Lock { salt, key: crypto::slow_key(code, &salt) }
    }
    /// Slow, too.
    pub fn fits(&self, code: &str) -> bool {
        Lock::with(code, self.salt) == *self
    }
}

/// Like Telegram, it leaves the choice to the person, as long as it's one.
pub fn good(code: &str) -> Result<(), &'static str> {
    if code.chars().count() < 4 { Err("Use at least 4 letters or digits. More are better.") } else { Ok(()) }
}

/// The secrets as they're kept while there's a passcode.
#[derive(Clone, Serialize, Deserialize)]
pub struct Sealed {
    locked: u32,
    salt: String,
    by_code: String,
    by_key: String,
}

const ABOUT: &[u8] = b"teleshelf secrets";

fn key_of(k: &RecoveryKey) -> Key {
    Key(blake3::derive_key("teleshelf v1 passcode recovery", &k.bytes()))
}

impl Sealed {
    pub fn new(s: &Secrets, l: &Lock) -> Sealed {
        let plain = Zeroizing::new(serde_json::to_vec(s).expect("it's plain"));
        let seal = |k: &Key| B64.encode(crypto::seal(k, ABOUT, &plain));
        Sealed { locked: 1, salt: B64.encode(l.salt), by_code: seal(&Key(l.key)), by_key: seal(&key_of(&s.recovery())) }
    }

    fn unseal(k: &Key, b: &str) -> Option<Secrets> {
        let plain = Zeroizing::new(crypto::open(k, ABOUT, &B64.decode(b).ok()?).ok()?);
        serde_json::from_slice(&plain).ok()
    }

    /// With the passcode. It stays set. Slow.
    pub fn open(&self, code: &str) -> Option<Secrets> {
        let l = Lock::with(code, B64.decode(&self.salt).ok()?.try_into().ok()?);
        let s = Sealed::unseal(&Key(l.key), &self.by_code)?;
        Some(Secrets { lock: Some(l), ..s })
    }

    /// With the recovery key. That takes the passcode off.
    pub fn open_by_key(&self, k: &RecoveryKey) -> Option<Secrets> {
        Sealed::unseal(&key_of(k), &self.by_key)
    }
}

/// What's kept: the secrets, or something to open first.
#[derive(Deserialize)]
#[serde(untagged)]
pub enum Kept {
    Locked(Sealed),
    Open(Secrets),
}

#[cfg(test)]
mod tests {
    use super::*;

    fn secrets() -> Secrets {
        Secrets { api_id: 7, api_hash: "abc".into(), bot_token: "1:x".into(), key: [9; 16], account: None, lock: None }
    }

    #[test]
    fn only_the_passcode_or_the_recovery_key_opens_it() {
        let s = secrets();
        let k = Sealed::new(&s, &Lock::new("12 34"));
        let text = serde_json::to_string(&k).unwrap();
        assert!(!text.contains("abc") && !text.contains("1:x"));
        let Kept::Locked(k) = serde_json::from_str(&text).unwrap() else { panic!("it's locked") };
        assert!(k.open("1234").is_none());
        let o = k.open("12 34").unwrap();
        assert!(o.bot_token == "1:x" && o.lock.as_ref().unwrap().fits("12 34") && !o.lock.as_ref().unwrap().fits("12 35"));
        assert!(k.open_by_key(&RecoveryKey::from_bytes([8; 16])).is_none());
        let o = k.open_by_key(&s.recovery()).unwrap();
        assert!(o.key == s.key && o.lock.is_none());
    }

    #[test]
    fn without_a_passcode_all_is_as_before() {
        // As the first version wrote it.
        let was = r#"{"api_id":7,"api_hash":"abc","bot_token":"1:x","key":[9,9,9,9,9,9,9,9,9,9,9,9,9,9,9,9]}"#;
        let Kept::Open(s) = serde_json::from_str(was).unwrap() else { panic!("it's open") };
        assert_eq!((s.api_id, s.key), (7, [9; 16]));
    }

    #[test]
    fn they_are_never_kept_open_while_there_is_a_passcode() {
        let d = crate::test_dir();
        let home = crate::home::Home { config: d.path().into(), data: d.path().join("shelf"), own: Some("test".into()) };
        let rt = tokio::runtime::Builder::new_current_thread().build().unwrap();
        let mut s = secrets();
        s.lock = Some(Lock::new("open sesame"));
        home.write_secrets(&s).unwrap();
        let text = std::fs::read_to_string(d.path().join("secrets.json")).unwrap();
        assert!(text.contains("by_code") && !text.contains("bot_token"), "{text}");
        let Some(Kept::Locked(k)) = rt.block_on(home.secrets(async {})).unwrap() else { panic!("it's locked") };
        // A change to an open shelf keeps the passcode.
        let mut o = k.open("open sesame").unwrap();
        o.bot_token = "2:y".into();
        home.write_secrets(&o).unwrap();
        let Some(Kept::Locked(k)) = rt.block_on(home.secrets(async {})).unwrap() else { panic!("still locked") };
        assert_eq!(k.open("open sesame").unwrap().bot_token, "2:y");
        // And without it, they're open again.
        home.write_secrets(&k.open_by_key(&s.recovery()).unwrap()).unwrap();
        assert!(matches!(rt.block_on(home.secrets(async {})).unwrap(), Some(Kept::Open(s)) if s.bot_token == "2:y"));
    }
}
