//! One Teleshelf at a time: a second start hands its wishes to the first.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};

use crate::os::{self, Ear, bytes_of, path_of};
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
    let Some(w) = LATE.lock().take() else { return };
    let Some(exe) = program() else { return };
    let mut c = std::process::Command::new(exe);
    match w {
        Wish::Show if HIDDEN.load(SeqCst) => c.arg("--hidden"),
        Wish::Show | Wish::Quit => &mut c,
        Wish::Add(l) => c.args(l),
        Wish::Backup(l) => c.arg("--backup").args(l),
    };
    eprintln!("teleshelf: starting again: {}", os::start_again(c));
}

pub struct Door(Ear);

/// The first gets the door; for a later one, the wish is passed on.
pub fn claim(tag: &str, wish: &Wish) -> Option<Door> {
    let mut b = match wish {
        Wish::Show => b"show".to_vec(),
        Wish::Quit => b"quit".to_vec(),
        Wish::Add(_) => b"add".to_vec(),
        Wish::Backup(_) => b"backup".to_vec(),
    };
    if let Wish::Add(all) | Wish::Backup(all) = wish {
        for p in all {
            b.push(0);
            b.extend(bytes_of(p));
        }
    }
    // Several may start at the same moment: whoever doesn't get the door
    // tells the one that did.
    for _ in 0..50 {
        if os::tell(tag, &b) {
            return None;
        }
        if let Some(e) = Ear::new(tag) {
            return Some(Door(e));
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    None
}

impl Door {
    pub fn listen(self, got: impl Fn(Wish) + Send + 'static) {
        std::thread::spawn(move || {
            self.0.listen(|b| {
                let mut parts = b.split(|b| *b == 0);
                let word = parts.next();
                let paths = parts.map(|p| path_of(p.to_vec())).collect();
                let wish = match word {
                    Some(b"add") => Wish::Add(paths),
                    Some(b"backup") => Wish::Backup(paths),
                    Some(b"quit") => Wish::Quit,
                    Some(b"show") => Wish::Show,
                    _ => return,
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
            })
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Many files chosen in the file manager start one Teleshelf each, all at
    /// the same moment.
    #[test]
    fn one_gets_the_door_and_hears_all_the_others() {
        let tag = format!("test-{}", crate::model::Id::new().hex());
        let (tx, rx) = std::sync::mpsc::channel();
        let mut doors = 0;
        std::thread::scope(|s| {
            let all: Vec<_> = (0..24).map(|n| (n, s.spawn({ let (tag, tx) = (tag.clone(), tx.clone()); move || {
                let w = Wish::Add(vec![format!("/a b/ع{n}").into(), format!("/c{n}").into()]);
                match claim(&tag, &w) {
                    Some(d) => {
                        d.listen(move |w| tx.send(w).unwrap());
                        Some(w)
                    }
                    None => None,
                }
            }}))).collect();
            for (_, t) in all {
                if let Some(w) = t.join().unwrap() {
                    doors += 1;
                    tx.send(w).unwrap();
                }
            }
        });
        assert_eq!(doors, 1);
        let mut got: Vec<Wish> = (0..24).map(|_| rx.recv_timeout(std::time::Duration::from_secs(10)).unwrap()).collect();
        got.sort_by_key(|w| format!("{w:?}"));
        let mut want: Vec<Wish> = (0..24).map(|n| Wish::Add(vec![format!("/a b/ع{n}").into(), format!("/c{n}").into()])).collect();
        want.sort_by_key(|w| format!("{w:?}"));
        assert_eq!(got, want);
        assert!(claim(&tag, &Wish::Show).is_none());
        assert_eq!(rx.recv_timeout(std::time::Duration::from_secs(10)).unwrap(), Wish::Show);
    }
}
