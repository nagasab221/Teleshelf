//! Files kept on this computer: whole, or the pieces read so far.

use crate::crypto::BLOCK_PLAIN;
use crate::model::Id;
use crate::os::{self, FileExt};
use parking_lot::Mutex;
use std::collections::HashMap;
use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::AtomicU64;

pub struct Blob {
    file: File,
    path: PathBuf,
    pub size: u64,
    have: Mutex<Have>,
    /// The block last read, by whoever is reading.
    pub at: AtomicU64,
}

struct Have {
    bits: Vec<u8>,
    left: u64,
    unsaved: u32,
}

fn bit(bits: &[u8], n: u64) -> bool {
    bits.get(n as usize / 8).is_some_and(|b| b >> (n % 8) & 1 == 1)
}

impl Blob {
    fn blocks(size: u64) -> u64 {
        size.div_ceil(BLOCK_PLAIN as u64)
    }
    pub fn has(&self, block: u64) -> bool {
        let h = self.have.lock();
        h.left == 0 || bit(&h.bits, block)
    }
    pub fn is_whole(&self) -> bool {
        self.have.lock().left == 0
    }
    /// Bytes that are here.
    pub fn held(&self) -> u64 {
        let left = self.have.lock().left;
        self.size.saturating_sub(left * BLOCK_PLAIN as u64).max((left == 0) as u64 * self.size)
    }
    pub fn read(&self, at: u64, buf: &mut [u8]) -> io::Result<()> {
        self.file.read_exact_at(buf, at)
    }
    pub fn put(&self, block: u64, data: &[u8]) -> io::Result<()> {
        if self.has(block) {
            return Ok(());
        }
        self.file.write_all_at(data, block * BLOCK_PLAIN as u64)?;
        let mut h = self.have.lock();
        if h.left > 0 && !bit(&h.bits, block) {
            h.bits[block as usize / 8] |= 1 << (block % 8);
            h.left -= 1;
            h.unsaved += 1;
            if h.left == 0 || h.unsaved >= 64 {
                self.save(&mut h)?;
            }
        }
        Ok(())
    }
    /// Lets go of up to `bytes` of pieces, those farthest from where it's
    /// being read. For files larger than the cache may be.
    pub fn shrink(&self, mut bytes: u64) -> u64 {
        let blocks = Blob::blocks(self.size);
        let at = self.at.load(std::sync::atomic::Ordering::Relaxed);
        let mut h = self.have.lock();
        if h.left == 0 {
            h.bits = vec![0xff; blocks.div_ceil(8) as usize];
        }
        let mut order: Vec<u64> = (0..blocks).filter(|n| bit(&h.bits, *n) && n.abs_diff(at) > 64).collect();
        order.sort_by_key(|n| std::cmp::Reverse(n.abs_diff(at)));
        let mut gone = vec![];
        for n in order {
            if bytes == 0 {
                break;
            }
            h.bits[n as usize / 8] &= !(1 << (n % 8));
            bytes = bytes.saturating_sub(BLOCK_PLAIN as u64);
            gone.push(n);
        }
        h.left = blocks - (0..blocks).filter(|n| bit(&h.bits, *n)).count() as u64;
        if h.left == 0 || self.save(&mut h).is_err() {
            return 0;
        }
        // Punching at odd places only frees whole pages in between, and on
        // Windows those are large. So what lies together goes together.
        gone.sort_unstable();
        for run in gone.chunk_by(|a, b| a + 1 == *b) {
            os::punch(&self.file, run[0] * BLOCK_PLAIN as u64, run.len() as u64 * BLOCK_PLAIN as u64);
        }
        gone.len() as u64 * BLOCK_PLAIN as u64
    }
    fn map(&self) -> PathBuf {
        self.path.with_extension("map")
    }
    fn save(&self, h: &mut Have) -> io::Result<()> {
        h.unsaved = 0;
        if h.left == 0 {
            // No map means whole.
            self.file.sync_data()?;
            return match fs::remove_file(self.map()) {
                Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
                _ => Ok(()),
            };
        }
        // The pieces have to be on the disk before the map says so.
        self.file.sync_data()?;
        let tmp = self.path.with_extension("map-new");
        fs::write(&tmp, &h.bits)?;
        fs::rename(tmp, self.map())
    }
    pub fn save_map(&self) {
        let mut h = self.have.lock();
        if h.unsaved > 0 {
            let _ = self.save(&mut h);
        }
    }
    pub fn path(&self) -> &Path {
        &self.path
    }
}

pub struct Cache {
    dir: PathBuf,
    open: Mutex<HashMap<Id, Arc<Blob>>>,
}

/// What a file in the cache folder is.
pub struct Kept {
    pub sid: Id,
    pub used: u64,
}

impl Cache {
    pub fn new(dir: PathBuf) -> io::Result<Cache> {
        fs::create_dir_all(&dir)?;
        Ok(Cache { dir, open: Default::default() })
    }

    pub fn path(&self, sid: Id) -> PathBuf {
        self.dir.join(sid.hex())
    }

    /// Whether any of it is here, without making anything.
    pub fn peek(&self, sid: Id, size: u64) -> Option<Arc<Blob>> {
        if let Some(b) = self.open.lock().get(&sid) {
            return Some(b.clone());
        }
        self.path(sid).exists().then(|| self.get(sid, size).ok()).flatten()
    }

    pub fn get(&self, sid: Id, size: u64) -> io::Result<Arc<Blob>> {
        let mut open = self.open.lock();
        if let Some(b) = open.get(&sid) {
            return Ok(b.clone());
        }
        if open.len() > 200 {
            open.retain(|_, b| {
                let used = Arc::strong_count(b) > 1;
                if !used {
                    b.save_map();
                }
                used
            });
        }
        let path = self.path(sid);
        let blocks = Blob::blocks(size);
        let new = !path.exists();
        let mut have = Have { bits: vec![0; blocks.div_ceil(8) as usize], left: blocks, unsaved: 0 };
        let map = path.with_extension("map");
        if new && blocks > 0 {
            // First, so that a file without a map is always whole.
            fs::write(&map, &have.bits)?;
        }
        let file = File::options().read(true).write(true).create(true).truncate(false).open(&path)?;
        if new {
            os::make_sparse(&file);
            file.set_len(size)?;
        } else if file.metadata()?.len() != size {
            // Not what it should be: start over.
            fs::write(&map, &have.bits)?;
            file.set_len(0)?;
            file.set_len(size)?;
        } else {
            match fs::read(&map) {
                Ok(b) if b.len() == have.bits.len() => {
                    have.left = blocks - (0..blocks).filter(|n| bit(&b, *n)).count() as u64;
                    have.bits = b;
                }
                Ok(_) => {}
                Err(e) if e.kind() == io::ErrorKind::NotFound => have.left = 0,
                Err(e) => return Err(e),
            }
        }
        let b = Arc::new(Blob { file, path, size, have: Mutex::new(have), at: AtomicU64::new(0) });
        open.insert(sid, b.clone());
        Ok(b)
    }

    /// Takes a finished file into the cache by moving it there.
    pub fn adopt(&self, sid: Id, from: &Path) -> io::Result<()> {
        self.open.lock().remove(&sid);
        let to = self.path(sid);
        let _ = fs::remove_file(to.with_extension("map"));
        fs::rename(from, to)
    }

    pub fn remove(&self, sid: Id) {
        self.open.lock().remove(&sid);
        let p = self.path(sid);
        // The file before the map: without a map it would count as whole.
        let _ = fs::remove_file(&p);
        let _ = fs::remove_file(p.with_extension("map"));
    }

    pub fn touch(&self, sid: Id) {
        let now = std::time::SystemTime::now();
        if let Some(b) = self.open.lock().get(&sid) {
            let _ = b.file.set_times(fs::FileTimes::new().set_accessed(now));
        }
    }

    /// Everything here, with the bytes it takes up.
    pub fn all(&self) -> Vec<(Kept, u64)> {
        let Ok(dir) = fs::read_dir(&self.dir) else { return vec![] };
        dir.flatten()
            .filter_map(|e| {
                let sid = Id::from_hex(&e.file_name().into_string().ok()?)?;
                let m = e.metadata().ok()?;
                // What was written just now may not be counted by the disk yet.
                let held = self.open.lock().get(&sid).map_or(0, |b| b.held());
                Some((Kept { sid, used: os::used(&m) }, os::room(&e.path(), &m).max(held)))
            })
            .collect()
    }

    pub fn in_use(&self, sid: Id) -> bool {
        self.open.lock().get(&sid).is_some_and(|b| Arc::strong_count(b) > 1)
    }

    pub fn save_maps(&self) {
        self.open.lock().values().for_each(|b| b.save_map());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pieces_are_remembered() {
        let d = crate::test_dir();
        let (id, size) = (Id::new(), 3 * BLOCK_PLAIN as u64 + 100);
        let piece = |n: u8, len| vec![n; len];
        {
            let c = Cache::new(d.path().into()).unwrap();
            assert!(c.peek(id, size).is_none());
            let b = c.get(id, size).unwrap();
            assert!(!b.is_whole() && !b.has(0));
            b.put(1, &piece(1, BLOCK_PLAIN)).unwrap();
            b.put(3, &piece(3, 100)).unwrap();
            c.save_maps();
        }
        let c = Cache::new(d.path().into()).unwrap();
        let b = c.peek(id, size).unwrap();
        assert!(b.has(1) && b.has(3) && !b.has(0) && !b.has(2));
        let mut buf = [0; 100];
        b.read(3 * BLOCK_PLAIN as u64, &mut buf).unwrap();
        assert_eq!(buf, [3; 100]);
        b.put(0, &piece(0, BLOCK_PLAIN)).unwrap();
        b.put(2, &piece(2, BLOCK_PLAIN)).unwrap();
        assert!(b.is_whole() && b.held() == size);
        assert_eq!(c.all().len(), 1);
        let c = Cache::new(d.path().into()).unwrap();
        assert!(c.get(id, size).unwrap().is_whole());
        // Cut short behind our back: not trusted.
        c.remove(id);
        assert!(c.all().is_empty() && c.peek(id, size).is_none());
        fs::write(c.path(id), b"short").unwrap();
        assert!(!c.get(id, size).unwrap().is_whole());
        assert!(c.get(Id::new(), 0).unwrap().is_whole());
    }
}
