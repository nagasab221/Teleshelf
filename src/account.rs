//! Accounts: what's needed to open a shelf, kept on a small server, locked so
//! that only the password or the recovery key opens it. The server never gets
//! either. The other side, and how the box is made, is in `server/README.md`.

use crate::crypto::{self, Key, RecoveryKey};
use crate::home::{Secrets, Shared};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as B64;
use serde::{Deserialize, Serialize};
use std::time::Duration;
use zeroize::Zeroize;

/// Where the accounts are.
const SERVER: &str = "https://teleshelf-accounts.madebymanara.workers.dev";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Oops {
    Offline,
    Taken,
    /// The name or the password. The server doesn't say which.
    Wrong,
    /// Too many tries; so many seconds.
    Wait(u64),
    /// Not one of ours, or damaged.
    Broken,
    Server,
}

impl std::fmt::Display for Oops {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Oops::Offline => f.write_str("The account server can't be reached. Check your connection, then try again."),
            Oops::Taken => f.write_str("Somebody has this username already. Choose another one."),
            Oops::Wrong => f.write_str("The username or the password is wrong."),
            Oops::Wait(s) => write!(f, "Too many tries. Wait {} minutes, then try again.", s.div_ceil(60).max(1)),
            Oops::Broken => f.write_str("What's saved in this account can't be read. It may come from a newer Teleshelf."),
            Oops::Server => f.write_str("Something went wrong on the account server. Try again later."),
        }
    }
}

type Result<T> = std::result::Result<T, Oops>;

/// Kept with the other secrets, so that changes can be saved without asking
/// for the password.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Account {
    pub name: String,
    auth: [u8; 32],
    lock: [u8; 32],
}

/// What an account opens.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct Shelf {
    pub v: u32,
    pub api_id: i32,
    pub api_hash: String,
    pub bot_token: String,
    /// The recovery key as it's written down.
    pub key: String,
    pub channel: i64,
    #[serde(default)]
    pub title: String,
    /// How the person likes Teleshelf to be. Older ones don't know of it.
    #[serde(default)]
    pub set: Option<Shared>,
}

impl Shelf {
    pub fn new(s: &Secrets, channel: i64, title: &str, set: Option<Shared>) -> Shelf {
        Shelf { v: 1, api_id: s.api_id, api_hash: s.api_hash.clone(), bot_token: s.bot_token.clone(), key: s.recovery().text(), channel, title: title.into(), set }
    }
    pub fn recovery(&self) -> Result<RecoveryKey> {
        RecoveryKey::parse(&self.key).ok_or(Oops::Broken)
    }

    fn seal(&self, name: &str, k: &[u8; 32]) -> String {
        B64.encode(crypto::seal(&Key(*k), name.as_bytes(), &serde_json::to_vec(self).expect("it's plain")))
    }
    fn open(name: &str, k: &[u8; 32], b: &str) -> Result<Shelf> {
        let b = B64.decode(b).map_err(|_| Oops::Broken)?;
        let b = crypto::open(&Key(*k), name.as_bytes(), &b).map_err(|_| Oops::Broken)?;
        serde_json::from_slice(&b).ok().filter(|s: &Shelf| s.v == 1).ok_or(Oops::Broken)
    }
}

/// As it's stored, or what's wrong with it.
pub fn good_name(s: &str) -> std::result::Result<String, &'static str> {
    let s = s.trim().to_lowercase();
    if s.len() < 3 || s.len() > 32 {
        return Err("A username has 3 to 32 letters.");
    }
    if !s.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"_.-".contains(&b)) || !s.as_bytes()[0].is_ascii_alphanumeric() {
        return Err("A username can have the letters a to z, digits, and _ . - in between.");
    }
    Ok(s)
}

/// Whoever gets hold of the server could try passwords at leisure.
pub fn good_password(name: &str, p: &str) -> std::result::Result<(), &'static str> {
    let l = p.to_lowercase();
    let kinds: std::collections::HashSet<char> = l.chars().collect();
    if p.chars().count() < 10 {
        return Err("Use at least 10 letters. A few words in a row are good, and easy to remember.");
    }
    if kinds.len() < 5 || ["password", "1234567890", "qwertyuiop", "teleshelf"].iter().any(|w| l.starts_with(w)) || name.len() > 3 && l.starts_with(name) {
        return Err("This password is too easy to guess. A few unrelated words in a row are good.");
    }
    Ok(())
}

fn hex(b: &[u8; 32]) -> String {
    b.iter().map(|b| format!("{b:02x}")).collect()
}

fn recovery_proof(k: &RecoveryKey) -> String {
    hex(&blake3::derive_key("teleshelf v1 account recovery", &k.bytes()))
}
fn recovery_lock(k: &RecoveryKey) -> [u8; 32] {
    blake3::derive_key("teleshelf v1 account recovery box", &k.bytes())
}

#[derive(Default, Deserialize)]
struct Answer {
    #[serde(default)]
    r#box: String,
    #[serde(default)]
    error: String,
    #[serde(default)]
    seconds: u64,
}

fn server() -> String {
    #[cfg(any(test, debug_assertions))]
    if let Ok(s) = std::env::var("TELESHELF_ACCOUNTS") {
        return s;
    }
    SERVER.into()
}

/// Whether there are accounts at all.
pub fn there() -> bool {
    !server().is_empty()
}

fn call(what: &str, body: serde_json::Value) -> Result<Answer> {
    let agent: ureq::Agent = ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs(25))).http_status_as_error(false).user_agent("teleshelf").build().into();
    let r = agent.post(format!("{}/v1/{what}", server())).header("content-type", "application/json").send(body.to_string());
    let mut r = r.map_err(|e| {
        if cfg!(debug_assertions) {
            eprintln!("account: {e}");
        }
        Oops::Offline
    })?;
    let status = r.status().as_u16();
    let text = r.body_mut().with_config().limit(64 << 10).read_to_string().map_err(|_| Oops::Offline)?;
    // Something in between answered, such as a page to sign in to a Wi-Fi.
    let a: Answer = serde_json::from_str(&text).map_err(|_| if status >= 500 { Oops::Server } else { Oops::Offline })?;
    match (status, a.error.as_str()) {
        (200..=299, _) => Ok(a),
        (_, "taken") => Err(Oops::Taken),
        (_, "wrong") => Err(Oops::Wrong),
        (_, "wait") => Err(Oops::Wait(a.seconds)),
        _ => Err(Oops::Server),
    }
}

/// All of these take a while and wait for the server: not for the window's
/// thread.
impl Account {
    /// Slow on purpose.
    pub fn new(name: &str, password: &str) -> Account {
        let salt = blake3::derive_key("teleshelf v1 account salt", name.as_bytes());
        let mut master = crypto::slow_key(password, salt[..16].try_into().expect("16 bytes"));
        let a = Account { name: name.into(), auth: blake3::derive_key("teleshelf v1 account login", &master), lock: blake3::derive_key("teleshelf v1 account box", &master) };
        master.zeroize();
        a
    }

    fn boxes(&self, s: &Shelf) -> Result<(String, String, String)> {
        let k = s.recovery()?;
        Ok((s.seal(&self.name, &self.lock), s.seal(&self.name, &recovery_lock(&k)), recovery_proof(&k)))
    }

    pub fn sign_up(name: &str, password: &str, s: &Shelf) -> Result<Account> {
        let a = Account::new(name, password);
        let (b, r, proof) = a.boxes(s)?;
        call("signup", serde_json::json!({ "name": a.name, "auth": hex(&a.auth), "recovery": proof, "box": b, "rbox": r }))?;
        Ok(a)
    }

    pub fn log_in(name: &str, password: &str) -> Result<(Account, Shelf)> {
        let a = Account::new(name, password);
        let r = call("login", serde_json::json!({ "name": a.name, "auth": hex(&a.auth) }))?;
        let s = Shelf::open(&a.name, &a.lock, &r.r#box)?;
        Ok((a, s))
    }

    /// What's in the account now, for a device that's logged in.
    pub fn look(&self) -> Result<Shelf> {
        let r = call("login", serde_json::json!({ "name": self.name, "auth": hex(&self.auth) }))?;
        Shelf::open(&self.name, &self.lock, &r.r#box)
    }

    /// The password is forgotten, but the recovery key is there.
    pub fn reset(name: &str, k: &RecoveryKey, password: &str) -> Result<(Account, Shelf)> {
        let r = call("login", serde_json::json!({ "name": name, "recovery": recovery_proof(k) }))?;
        let s = Shelf::open(name, &recovery_lock(k), &r.r#box)?;
        let a = Account::new(name, password);
        let (b, r, _) = a.boxes(&s)?;
        call("save", serde_json::json!({ "name": name, "recovery": recovery_proof(k), "new_auth": hex(&a.auth), "box": b, "rbox": r }))?;
        Ok((a, s))
    }

    /// Saves what's changed, such as a new bot. The shelf stays the same one.
    pub fn save(&self, s: &Shelf) -> Result<()> {
        let (b, r, _) = self.boxes(s)?;
        call("save", serde_json::json!({ "name": self.name, "auth": hex(&self.auth), "box": b, "rbox": r })).map(|_| ())
    }

    pub fn change_password(&self, old: &str, new: &str, s: &Shelf) -> Result<Account> {
        if Account::new(&self.name, old) != *self {
            return Err(Oops::Wrong);
        }
        let a = Account::new(&self.name, new);
        let (b, r, _) = a.boxes(s)?;
        call("save", serde_json::json!({ "name": self.name, "auth": hex(&self.auth), "new_auth": hex(&a.auth), "box": b, "rbox": r }))?;
        Ok(a)
    }

    pub fn delete(&self) -> Result<()> {
        call("delete", serde_json::json!({ "name": self.name, "auth": hex(&self.auth) })).map(|_| ())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shelf() -> Shelf {
        Shelf { v: 1, api_id: 7, api_hash: "h".into(), bot_token: "1:t".into(), key: RecoveryKey::new_random().text(), channel: 42, title: "My shelf".into(), set: Some(Shared::default()) }
    }

    #[test]
    fn only_the_right_password_or_recovery_key_opens_the_box() {
        let s = shelf();
        let a = Account::new("ann", "four unrelated words");
        assert!(a == Account::new("ann", "four unrelated words"));
        let (b, r, _) = a.boxes(&s).unwrap();
        assert!(Shelf::open("ann", &a.lock, &b).unwrap() == s);
        assert!(Shelf::open("ann", &recovery_lock(&s.recovery().unwrap()), &r).unwrap() == s);
        assert!(Shelf::open("ann", &Account::new("ann", "four unrelated wordz").lock, &b).is_err());
        assert!(Shelf::open("bob", &a.lock, &b).is_err(), "swapped for somebody else's");
        assert!(a.auth != a.lock && Account::new("bob", "four unrelated words").auth != a.auth);
        assert!(!b.contains(&s.bot_token) && b.len() < 8192);
    }

    #[test]
    fn names_and_passwords_are_looked_at() {
        assert_eq!(good_name(" Ann_7 ").unwrap(), "ann_7");
        for bad in ["ab", "", "with space", "-ann", "änn", &"a".repeat(33)] {
            assert!(good_name(bad).is_err(), "{bad}");
        }
        assert!(good_password("ann", "correct horse battery").is_ok());
        for bad in ["short", "aaaaaaaaaaaaa", "password12345", "1234567890"] {
            assert!(good_password("ann", bad).is_err(), "{bad}");
        }
        assert!(good_password("fabri", "fabri2026!x").is_err());
    }

    /// Against the real worker on this computer: `TELESHELF_ACCOUNTS=http://127.0.0.1:8798`.
    #[test]
    fn the_whole_way_with_a_server() {
        if std::env::var_os("TELESHELF_ACCOUNTS").is_none() {
            return;
        }
        let mut s = shelf();
        let name = format!("t{}", u32::from_le_bytes(crypto::random()));
        let a = Account::sign_up(&name, "four unrelated words", &s).unwrap();
        assert!(matches!(Account::sign_up(&name, "other unrelated words", &s), Err(Oops::Taken)));
        assert!(Account::log_in(&name, "four unrelated words").unwrap() == (a.clone(), s.clone()));
        assert!(matches!(Account::log_in(&name, "wrong unrelated words"), Err(Oops::Wrong)));
        s.bot_token = "2:new".into();
        s.set = Some(Shared { changed: 5, ..Default::default() });
        a.save(&s).unwrap();
        assert!(a.look().unwrap() == s);
        assert_eq!(Account::log_in(&name, "four unrelated words").unwrap().1.bot_token, "2:new");
        assert!(matches!(a.change_password("not the old one", "brand new password", &s), Err(Oops::Wrong)));
        let b = a.change_password("four unrelated words", "brand new password", &s).unwrap();
        assert!(matches!(a.save(&s), Err(Oops::Wrong)), "the other device has to log in again");
        assert!(matches!(Account::reset(&name, &RecoveryKey::new_random(), "a third password"), Err(Oops::Wrong)));
        let (c, got) = Account::reset(&name, &s.recovery().unwrap(), "a third password").unwrap();
        assert!(got == s && Account::log_in(&name, "a third password").is_ok() && b.delete().is_err());
        c.delete().unwrap();
        assert!(matches!(Account::log_in(&name, "a third password"), Err(Oops::Wrong)));
    }
}
