//! Opening parts that were downloaded from the channel by hand, with nothing
//! but the recovery key.

use crate::crypto::{self, BLOCK, Key, RecoveryKey};
use crate::model::{Content, Id, Label, TRAILER};
use std::collections::{BTreeMap, HashMap};
use std::fs::File;
use std::io::{self, BufWriter, Write};
use crate::os::FileExt;
use std::path::{Path, PathBuf};

#[derive(Debug, Default, PartialEq)]
pub struct Unlocked {
    pub files: Vec<PathBuf>,
    /// Names of files with parts missing, and which.
    pub missing: Vec<(String, Vec<u32>)>,
    pub damaged: Vec<String>,
    /// Not from this shelf, or not parts at all.
    pub foreign: usize,
}

fn label(p: &Path, key: &Key) -> Option<Label> {
    let f = File::open(p).ok()?;
    let len = f.metadata().ok()?.len();
    let mut b = vec![0; TRAILER];
    f.read_exact_at(&mut b, len.checked_sub(TRAILER as u64)?).ok()?;
    Label::from_trailer(key, &b)
}

/// Puts together every file whose parts are all among `parts`, into `to`.
pub fn unlock(parts: &[PathBuf], key: &RecoveryKey, to: &Path) -> io::Result<Unlocked> {
    let key = key.label_key();
    let mut out = Unlocked::default();
    let mut all: HashMap<(Id, Id), BTreeMap<u32, (Label, &PathBuf)>> = HashMap::new();
    for p in parts {
        match label(p, &key) {
            Some(l) => {
                all.entry((l.id, l.sid)).or_default().insert(l.part, (l, p));
            }
            None => out.foreign += 1,
        }
    }
    let mut all: Vec<_> = all.into_values().collect();
    all.sort_by(|a, b| a.values().next().map(|x| &x.0.path).cmp(&b.values().next().map(|x| &x.0.path)));
    for have in all {
        let l = have.values().next().expect("at least one").0.clone();
        let c = Content { sid: l.sid, key: Key(l.key), size: l.size, ..Content::new(l.size, l.part_blocks) };
        let gone: Vec<u32> = (0..c.part_count()).filter(|n| !have.contains_key(n)).map(|n| n + 1).collect();
        if !gone.is_empty() {
            out.missing.push((l.path.clone(), gone));
            continue;
        }
        // Names come from the parts; they mustn't lead out of the folder.
        let safe: PathBuf = l.path.split('/').filter(|n| !n.is_empty() && *n != "." && *n != "..").map(|n| crate::os::disk_name(n).into_owned()).collect();
        let mut path = to.join(&safe);
        let (stem, end) = (path.file_stem().unwrap_or_default().to_string_lossy().into_owned(), path.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default());
        let mut n = 2;
        while path.exists() {
            path.set_file_name(format!("{stem} ({n}){end}"));
            n += 1;
        }
        std::fs::create_dir_all(path.parent().expect("it's in a folder"))?;
        let tmp = path.with_file_name(format!(".{}.teleshelf", path.file_name().unwrap_or_default().to_string_lossy()));
        if write(&have, &c, &tmp)? {
            let f = File::options().write(true).open(&tmp)?;
            let _ = f.set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_millis(l.modified.max(0) as u64));
            std::fs::rename(&tmp, &path)?;
            out.files.push(path);
        } else {
            let _ = std::fs::remove_file(&tmp);
            out.damaged.push(l.path.clone());
        }
    }
    Ok(out)
}

/// False if something in there isn't what it was.
fn write(have: &BTreeMap<u32, (Label, &PathBuf)>, c: &Content, to: &Path) -> io::Result<bool> {
    let mut w = BufWriter::with_capacity(1 << 20, File::create(to)?);
    for (n, (l, p)) in have {
        let f = File::open(p)?;
        let mut h = blake3::Hasher::new();
        let first = *n as u64 * c.part_blocks as u64;
        let mut left = c.part_len(*n);
        let mut b = first;
        while left > 0 {
            let len = c.block_len(b);
            let mut buf = vec![0; crypto::sealed_len(len as u64) as usize];
            f.read_exact_at(&mut buf, (b - first) * BLOCK as u64)?;
            let Ok(plain) = crypto::open_block(&c.key, &c.sid.0, b, &buf) else { return Ok(false) };
            h.update(&plain);
            w.write_all(&plain)?;
            left -= len as u64;
            b += 1;
        }
        if *h.finalize().as_bytes() != l.hash {
            return Ok(false);
        }
    }
    w.into_inner().map_err(|e| e.into_error())?.sync_all()?;
    Ok(true)
}
