//! One Teleshelf at a time: a second start hands its wishes to the first.

use std::io::{Read, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::time::Duration;

#[derive(Clone, Debug, PartialEq)]
pub enum Wish {
    Show,
    /// Files and folders to put on the shelf.
    Add(Vec<PathBuf>),
    /// Folders to keep on the shelf.
    Backup(Vec<PathBuf>),
    Quit,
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
                match word {
                    Some(b"add") => got(Wish::Add(paths)),
                    Some(b"backup") => got(Wish::Backup(paths)),
                    Some(b"quit") => got(Wish::Quit),
                    Some(b"show") => got(Wish::Show),
                    _ => {}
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
