//! One Teleshelf at a time: a second start hands its wishes to the first.

use std::io::{Read, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::time::Duration;

use parking_lot::Mutex;

#[derive(Clone, Debug, PartialEq)]
pub enum Wish {
    Show,
    /// Files and folders to put on the shelf.
    Add(Vec<PathBuf>),
    /// Folders to keep on the shelf.
    Backup(Vec<PathBuf>),
    Quit,
}

/// What was asked for while this one was closing already.
static LATE: Mutex<Option<Wish>> = Mutex::new(None);
static CLOSING: AtomicBool = AtomicBool::new(false);
/// It was out of sight, and comes back like that.
static HIDDEN: AtomicBool = AtomicBool::new(false);

/// From now on wishes are for the one that comes next.
pub fn closing() {
    CLOSING.store(true, SeqCst);
}

/// Closes to come back as whatever has its place by then.
pub fn restart(hidden: bool) {
    HIDDEN.store(hidden, SeqCst);
    *LATE.lock() = Some(Wish::Show);
    closing();
}

/// Where this program is. After an update the old file is gone, and the new
/// one has its name.
pub fn program() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    Some(exe.to_str().and_then(|p| p.strip_suffix(" (deleted)")).map_or(exe.clone(), PathBuf::from))
}

/// At the very end: starts again if someone asked for that meanwhile.
pub fn again() {
    use std::os::unix::process::CommandExt;
    let Some(w) = LATE.lock().take() else { return };
    let Some(exe) = program() else { return };
    let mut c = std::process::Command::new(exe);
    match w {
        Wish::Show if HIDDEN.load(SeqCst) => c.arg("--hidden"),
        Wish::Show | Wish::Quit => &mut c,
        Wish::Add(l) => c.args(l),
        Wish::Backup(l) => c.arg("--backup").args(l),
    };
    eprintln!("teleshelf: starting again: {}", c.exec());
}

pub struct Door {
    listener: UnixListener,
    path: PathBuf,
}

fn path(tag: &str) -> PathBuf {
    let dir = std::env::var_os("XDG_RUNTIME_DIR").map_or_else(std::env::temp_dir, PathBuf::from);
    dir.join(format!("teleshelf{tag}.sock"))
}

/// The first gets the door; for a later one, the wish is passed on.
pub fn claim(tag: &str, wish: &Wish) -> Option<Door> {
    use std::os::unix::ffi::OsStrExt;
    let path = path(tag);
    if let Ok(mut s) = UnixStream::connect(&path) {
        let mut b = match wish {
            Wish::Show => b"show".to_vec(),
            Wish::Quit => b"quit".to_vec(),
            Wish::Add(_) => b"add".to_vec(),
            Wish::Backup(_) => b"backup".to_vec(),
        };
        if let Wish::Add(all) | Wish::Backup(all) = wish {
            for p in all {
                b.push(0);
                b.extend(p.as_os_str().as_bytes());
            }
        }
        if s.write_all(&b).is_ok() {
            return None;
        }
    }
    // Nobody answers there any more.
    let _ = std::fs::remove_file(&path);
    let listener = UnixListener::bind(&path).ok()?;
    Some(Door { listener, path })
}

impl Door {
    pub fn listen(self, got: impl Fn(Wish) + Send + 'static) {
        std::thread::spawn(move || {
            use std::os::unix::ffi::OsStrExt;
            for s in self.listener.incoming() {
                let Ok(mut s) = s else { continue };
                let _ = s.set_read_timeout(Some(Duration::from_secs(2)));
                let mut b = vec![];
                let _ = s.read_to_end(&mut b);
                let mut parts = b.split(|b| *b == 0);
                let word = parts.next();
                let paths = parts.map(|p| PathBuf::from(std::ffi::OsStr::from_bytes(p))).collect();
                let wish = match word {
                    Some(b"add") => Wish::Add(paths),
                    Some(b"backup") => Wish::Backup(paths),
                    Some(b"quit") => Wish::Quit,
                    Some(b"show") => Wish::Show,
                    _ => continue,
                };
                if CLOSING.load(SeqCst) {
                    let mut late = LATE.lock();
                    if wish == Wish::Show {
                        HIDDEN.store(false, SeqCst);
                    }
                    *late = match (wish, late.take()) {
                        (Wish::Quit, _) => None,
                        // Files count for more than just a window.
                        (Wish::Show, Some(l)) => Some(l),
                        (w, _) => Some(w),
                    };
                } else {
                    got(wish);
                }
            }
        });
    }
}

impl Drop for Door {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}
