//! New versions: finds out about them, fetches them and puts them in place.
//!
//! `latest` on the server is a line with a signature and, below it, what it's
//! the signature of: a little JSON that names the newest version and the
//! checksum of its file. The key it's signed with never leaves the computer
//! where Teleshelf is made, so whoever gets hold of the server can't hand out
//! anything. See `packaging/publish.sh`.

use aws_lc_rs::{digest, signature};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as B64;
use serde::Deserialize;
use std::collections::HashMap;
use std::io::{Read, Write};
use std::path::Path;
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::time::Duration;

const SERVER: &str = "https://teleshelf-updates.madebymanara.workers.dev";
const KEY: &str = "335d6b8492f05cd28f1977f848b92d83136c777cf2aec095b069104552322d4e";
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
const MOST: u64 = 200 << 20;

/// A version that's newer than this one.
#[derive(Clone, Debug, PartialEq)]
pub struct New {
    pub version: String,
    /// What's new in it, a line each.
    pub notes: Vec<String>,
    pub size: u64,
    file: String,
    sha256: String,
}

#[derive(Deserialize)]
struct Latest {
    version: String,
    #[serde(default)]
    notes: Vec<String>,
    /// For each kind of computer.
    files: HashMap<String, File>,
}

#[derive(Deserialize)]
struct File {
    name: String,
    size: u64,
    sha256: String,
}

fn kind() -> String {
    format!("{}-{}", std::env::consts::OS, std::env::consts::ARCH)
}

/// Another place to look can't do harm: it has to be signed all the same.
fn server() -> String {
    std::env::var("TELESHELF_UPDATES").unwrap_or_else(|_| SERVER.into())
}

fn numbers(v: &str) -> Option<Vec<u32>> {
    v.split('.').map(|n| n.parse().ok()).collect::<Option<Vec<u32>>>().filter(|l| l.len() == 3)
}

fn newer(a: &str, than: &str) -> bool {
    matches!((numbers(a), numbers(than)), (Some(a), Some(b)) if a > b)
}

fn unhex(s: &str) -> Vec<u8> {
    s.as_bytes().chunks(2).filter_map(|c| u8::from_str_radix(std::str::from_utf8(c).ok()?, 16).ok()).collect()
}

/// What's in there, if it's from us and newer than `now`.
fn read(b: &[u8], key: &[u8], now: &str, kind: &str) -> Result<Option<New>, String> {
    let bad = "What the update server says isn't genuine, so it was ignored.";
    let n = b.iter().position(|b| *b == b'\n').ok_or(bad)?;
    let sig = B64.decode(b[..n].trim_ascii()).map_err(|_| bad)?;
    signature::UnparsedPublicKey::new(&signature::ED25519, key).verify(&b[n + 1..], &sig).map_err(|_| bad)?;
    let mut l: Latest = serde_json::from_slice(&b[n + 1..]).map_err(|_| "The newest version is described in a way this one doesn't understand.")?;
    if !newer(&l.version, now) {
        return Ok(None);
    }
    // There may be none for this kind of computer.
    let Some(f) = l.files.remove(kind) else { return Ok(None) };
    if f.name.is_empty() || f.size > MOST || !f.name.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b)) {
        return Err(bad.into());
    }
    Ok(Some(New { version: l.version, notes: l.notes, size: f.size, file: f.name, sha256: f.sha256 }))
}

fn agent() -> ureq::Agent {
    // The file may take long on a busy line, but not without a word in between.
    ureq::Agent::config_builder().timeout_connect(Some(Duration::from_secs(20))).timeout_recv_response(Some(Duration::from_secs(30))).timeout_recv_body(Some(Duration::from_secs(1800))).user_agent("teleshelf").build().into()
}

const OFFLINE: &str = "The update server can't be reached right now.";

/// Asks for the newest version. Waits for the server.
pub fn look() -> Result<Option<New>, String> {
    let mut r = agent().get(format!("{}/latest", server())).call().map_err(|e| match e {
        // Nothing was ever put there.
        ureq::Error::StatusCode(404) => "There are no updates yet.",
        _ => OFFLINE,
    })?;
    let b = r.body_mut().with_config().limit(64 << 10).read_to_vec().map_err(|_| OFFLINE)?;
    read(&b, &unhex(&key()), VERSION, &kind())
}

/// Only builds for testing take another key, to try an update with one that
/// isn't the real thing.
fn key() -> String {
    #[cfg(debug_assertions)]
    if let Ok(k) = std::env::var("TELESHELF_UPDATE_KEY") {
        return k;
    }
    KEY.into()
}


/// Whether this one can be replaced: only where the installer puts it.
pub fn possible() -> bool {
    crate::os::installed().is_some_and(|h| crate::single::program().is_some_and(|p| p == h || h.canonicalize().is_ok_and(|h| h == p)))
}

/// Fetches it into `dir`, checks it, and puts it in place of this one, which
/// goes on until it's started again. Takes a while.
pub fn install(new: &New, dir: &Path, got: &AtomicU64, stop: &AtomicBool) -> Result<(), String> {
    let r = (|| {
        let disk = |e: std::io::Error| format!("The update couldn't be written to the disk: {e}");
        let _ = std::fs::remove_dir_all(dir);
        std::fs::create_dir_all(dir.join("new")).map_err(disk)?;
        // On Windows it's the program itself, which is its own installer.
        let to = dir.join(if cfg!(windows) { "new/teleshelf.exe" } else { "update.tar.gz" });
        let r = agent().get(format!("{}/{}", server(), new.file)).call().map_err(|_| OFFLINE)?;
        take(r.into_body().into_reader(), &to, new, got, stop)?;
        let run = |c: &mut Command| -> Result<String, String> {
            let o = c.output().map_err(|e| format!("The update couldn't be put in place: {e}"))?;
            if o.status.success() {
                return Ok(String::from_utf8_lossy(&o.stdout).into_owned());
            }
            let why = String::from_utf8_lossy(&o.stderr);
            Err(format!("The update couldn't be put in place: {}", why.lines().last().unwrap_or("nobody knows why")))
        };
        if !cfg!(windows) {
            run(Command::new("tar").arg("-xzf").arg(&to).arg("-C").arg(dir.join("new")).arg("--strip-components=1"))?;
        }
        let program = dir.join("new").join(format!("teleshelf{}", std::env::consts::EXE_SUFFIX));
        // It has to start here before it may replace this one.
        let says = run(Command::new(&program).arg("--version"))?;
        if says.trim() != format!("Teleshelf {}", new.version) {
            return Err("The new version doesn't start on this computer, so this one stays.".into());
        }
        if stop.load(Relaxed) {
            return Err(String::new());
        }
        if cfg!(windows) {
            run(Command::new(&program).args(["--install", "--update"]))?;
        } else {
            run(Command::new("sh").arg(dir.join("new/install.sh")).arg("--update"))?;
        }
        Ok(())
    })();
    let _ = std::fs::remove_dir_all(dir);
    r
}

/// Writes it down and checks it. An empty error means it was called off.
fn take(mut from: impl Read, to: &Path, new: &New, got: &AtomicU64, stop: &AtomicBool) -> Result<(), String> {
    let disk = |e: std::io::Error| format!("The update couldn't be written to the disk: {e}");
    let mut f = std::fs::File::create(to).map_err(disk)?;
    let mut sum = digest::Context::new(&digest::SHA256);
    let mut b = vec![0; 64 << 10];
    let mut all = 0;
    got.store(0, Relaxed);
    loop {
        let n = from.read(&mut b).map_err(|_| "The connection broke off. Try again.")?;
        if stop.load(Relaxed) {
            return Err(String::new());
        }
        if n == 0 {
            break;
        }
        all += n as u64;
        if all > new.size {
            break;
        }
        sum.update(&b[..n]);
        f.write_all(&b[..n]).map_err(disk)?;
        got.store(all, Relaxed);
    }
    if all != new.size || sum.finish().as_ref() != unhex(&new.sha256) {
        return Err("The update didn't arrive the way it was made. Try again later.".into());
    }
    f.sync_all().map_err(disk)
}

#[cfg(test)]
mod tests {
    use super::*;
    use aws_lc_rs::signature::{Ed25519KeyPair, KeyPair};

    fn signed(k: &Ed25519KeyPair, s: &str) -> Vec<u8> {
        [B64.encode(k.sign(s.as_bytes())).as_bytes(), b"\n", s.as_bytes()].concat()
    }

    #[test]
    fn only_what_is_signed_and_newer() {
        let k = Ed25519KeyPair::generate().unwrap();
        let p = k.public_key().as_ref().to_vec();
        let s = r#"{"version":"0.10.0","notes":["More room"],"files":{"linux-x86_64":{"name":"t.tar.gz","size":3,"sha256":"00"}}}"#;
        let b = signed(&k, s);
        let n = read(&b, &p, "0.9.1", "linux-x86_64").unwrap().unwrap();
        assert_eq!((n.version.as_str(), n.notes.len(), n.size), ("0.10.0", 1, 3));
        // The same one, an older one, and another kind of computer.
        for (now, kind) in [("0.10.0", "linux-x86_64"), ("1.0.0", "linux-x86_64"), ("0.9.1", "linux-aarch64")] {
            assert_eq!(read(&b, &p, now, kind), Ok(None));
        }
        // Somebody changed it, or signed it themselves.
        let mut x = b.clone();
        let at = x.len() - 6;
        x[at] ^= 1;
        assert!(read(&x, &p, "0.9.1", "linux-x86_64").is_err());
        assert!(read(&signed(&Ed25519KeyPair::generate().unwrap(), s), &p, "0.9.1", "linux-x86_64").is_err());
        assert!(read(b"", &p, "0.9.1", "linux-x86_64").is_err());
        assert!(read(b"<html>Sign in to the Wi-Fi</html>\n", &p, "0.9.1", "linux-x86_64").is_err());
        let out = signed(&k, &s.replace("t.tar.gz", "../t"));
        assert!(read(&out, &p, "0.9.1", "linux-x86_64").is_err());
        assert_eq!(unhex(KEY).len(), 32);
    }

    #[test]
    fn a_damaged_file_is_refused() {
        let d = tempfile::tempdir().unwrap();
        let (got, stop) = (AtomicU64::new(0), AtomicBool::new(false));
        let sum = digest::digest(&digest::SHA256, b"program");
        let n = New { version: "1.0.0".into(), notes: vec![], size: 7, file: "x".into(), sha256: sum.as_ref().iter().map(|b| format!("{b:02x}")).collect() };
        let f = d.path().join("f");
        assert_eq!(take(&b"program"[..], &f, &n, &got, &stop), Ok(()));
        assert_eq!(got.load(Relaxed), 7);
        for bad in [&b"progrem"[..], b"prog", b"program and more"] {
            assert!(take(bad, &f, &n, &got, &stop).is_err());
        }
        stop.store(true, Relaxed);
        assert_eq!(take(&b"program"[..], &f, &n, &got, &stop), Err(String::new()));
    }
}
