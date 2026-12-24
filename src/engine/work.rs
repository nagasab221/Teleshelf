//! Files being written to, from the mounted folder. Each gets a copy of its
//! own; when the last writer is done, it goes up as a new version.

use super::*;
use std::fs::File;
use std::io;
use std::os::unix::fs::FileExt;

pub struct Work {
    file: File,
    path: PathBuf,
    writers: Mutex<u32>,
    changed: AtomicBool,
    closed: Mutex<Instant>,
}

impl Work {
    pub fn size(&self) -> u64 {
        self.file.metadata().map_or(0, |m| m.len())
    }
    pub fn read(&self, at: u64, len: usize) -> io::Result<Vec<u8>> {
        let len = self.size().saturating_sub(at).min(len as u64) as usize;
        let mut b = vec![0; len];
        self.file.read_exact_at(&mut b, at)?;
        Ok(b)
    }
    pub fn write(&self, at: u64, data: &[u8]) -> io::Result<()> {
        self.changed.store(true, Relaxed);
        self.file.write_all_at(data, at)
    }
    pub fn set_len(&self, len: u64) -> io::Result<()> {
        if len != self.size() {
            self.changed.store(true, Relaxed);
            self.file.set_len(len)?;
        }
        Ok(())
    }
    pub fn sync(&self) -> io::Result<()> {
        self.file.sync_data()
    }
}

/// How long after closing a file it's taken as finished: programs like to
/// close and open again.
const SETTLE: Duration = Duration::from_millis(1200);

impl Engine {
    fn work_path(&self, id: Id) -> PathBuf {
        self.dir.join("work").join(id.hex())
    }

    /// A new, empty file, open for writing.
    pub fn create(&self, parent: Id, name: &str) -> io::Result<(Id, Arc<Work>)> {
        let name = clean_name(name).ok_or(io::ErrorKind::InvalidInput)?;
        let id = {
            let mut c = self.change();
            if !c.st.index.is_dir(parent) {
                return Err(io::ErrorKind::NotFound.into());
            }
            if c.st.index.child(parent, &name).is_some() {
                return Err(io::ErrorKind::AlreadyExists.into());
            }
            let i = c.st.index.new_item(parent, &name, Some(Content::new(0, self.part_blocks)));
            c.st.index.put(i, false)
        };
        let w = self.begin_work(id, None)?;
        w.changed.store(true, Relaxed);
        Ok((id, w))
    }

    /// A new file with this in it. If the name is taken, it gets a number.
    pub fn add_bytes(&self, parent: Id, name: &str, b: &[u8]) -> io::Result<Id> {
        let name = self.look(|ix| ix.free_name(parent, name, None));
        let (id, w) = self.create(parent, &name)?;
        let r = w.write(0, b);
        self.close_work(id);
        r.map(|_| id)
    }

    /// Opens a file for changing it. Unless `empty`, all of it has to be here
    /// first, which may take a while.
    pub async fn open_work(&self, id: Id, empty: bool, patience: Duration) -> Result<Arc<Work>, down::ReadError> {
        let disk = |e: io::Error| down::ReadError::Disk(up::plain(&e));
        if let Some(w) = self.works.lock().get(&id) {
            *w.writers.lock() += 1;
            if empty {
                w.set_len(0).map_err(disk)?;
            }
            return Ok(w.clone());
        }
        let from = if empty {
            None
        } else {
            let (c, source) = {
                let st = self.st.lock();
                match st.here.get(&id).and_then(|h| h.pending.as_ref()) {
                    Some(p) => (p.content.clone(), Some(self.source_path(p))),
                    None => (st.index.get(id).and_then(|i| i.content.clone()).ok_or(down::ReadError::Lost("it's gone".into()))?, None),
                }
            };
            Some(match source {
                Some(p) => p,
                None if let Some(p) = self.origin(&c) => p,
                None => {
                    let mut at = 0;
                    while at < c.size {
                        let step = 8 * crate::crypto::BLOCK_PLAIN;
                        // Into the cache, as it's copied from there.
                        self.read_cached(&c, at, step, patience).await?;
                        at += step as u64;
                    }
                    self.cache.path(c.sid)
                }
            })
        };
        let e = self.arc();
        let w = tokio::task::spawn_blocking(move || e.begin_work(id, from.as_deref())).await.expect("copying doesn't panic").map_err(disk)?;
        if empty {
            w.changed.store(true, Relaxed);
        }
        Ok(w)
    }

    fn begin_work(&self, id: Id, from: Option<&Path>) -> io::Result<Arc<Work>> {
        let path = self.work_path(id);
        if let Some(from) = from {
            // Shares the space with the original where the disk can do that.
            std::fs::copy(from, &path)?;
        }
        let mut works = self.works.lock();
        if let Some(w) = works.get(&id) {
            *w.writers.lock() += 1;
            return Ok(w.clone());
        }
        let file = File::options().read(true).write(true).create(true).truncate(from.is_none()).open(&path)?;
        let w = Arc::new(Work { file, path, writers: Mutex::new(1), changed: AtomicBool::new(false), closed: Mutex::new(Instant::now()) });
        works.insert(id, w.clone());
        drop(works);
        self.st.lock().set_here(id, |h| h.work = true);
        // Whatever was on its way up is old now.
        if let Some(t) = self.ups.lock().remove(&id) {
            t.abort();
        }
        Ok(w)
    }

    /// One writer is done.
    pub fn close_work(&self, id: Id) {
        let last = match self.works.lock().get(&id) {
            Some(w) => {
                let mut n = w.writers.lock();
                *n = n.saturating_sub(1);
                *w.closed.lock() = Instant::now();
                *n == 0
            }
            None => false,
        };
        if last {
            let e = self.arc();
            self.rt.spawn(async move {
                tokio::time::sleep(SETTLE + Duration::from_millis(50)).await;
                let _ = tokio::task::spawn_blocking(move || e.commit(id, SETTLE)).await;
            });
        }
    }

    /// Everything that isn't being written to any more, right away.
    pub(super) fn commit_works(&self) {
        let ids: Vec<Id> = self.works.lock().keys().copied().collect();
        ids.into_iter().for_each(|id| self.commit(id, Duration::ZERO));
    }

    fn commit(&self, id: Id, settled: Duration) {
        // Readers of the old state and of the new one must not meet in between.
        let mut st = self.st.lock();
        let mut works = self.works.lock();
        let Some(w) = works.get(&id) else { return };
        if *w.writers.lock() > 0 || w.closed.lock().elapsed() < settled {
            return;
        }
        let w = works.remove(&id).expect("just seen");
        self.take_in(&mut st, id, &w.path, w.changed.load(Relaxed), w.size());
        drop((works, st));
        self.go_up.notify_waiters();
        self.go_up.notify_one();
        self.entry_changed(id);
        self.tell();
    }

    /// Makes a finished working copy the file's new content.
    fn take_in(&self, st: &mut State, id: Id, path: &Path, changed: bool, size: u64) {
        let gone = st.index.get(id).is_none();
        if gone || !changed {
            let _ = std::fs::remove_file(path);
            st.set_here(id, |h| h.work = false);
            return;
        }
        let content = Content::new(size, self.part_blocks);
        if let Err(e) = self.cache.adopt(content.sid, path) {
            eprintln!("teleshelf: {} couldn't be taken in: {e}", path.display());
            return;
        }
        if let Some(old) = st.here.get(&id).and_then(|h| h.pending.clone()) {
            st.add_litter(old.content.parts.iter().map(|p| p.msg));
            self.forget_content(&old.content);
        }
        // Never up before: there's nothing older to fall back on.
        if st.index.get(id).is_some_and(|i| !i.is_up()) {
            let c = content.clone();
            st.index.edit(id, false, |i| i.content = Some(c));
        }
        st.set_here(id, |h| {
            h.work = false;
            h.pending = Some(Pending { content, source: Source::Cache, going: None, queued: now(), paused: false, failed: None, from: 0 });
        });
    }

    /// After being cut off: what was written so far is kept.
    pub(super) fn recover_works(&self) {
        let mut st = self.st.lock();
        let ids: Vec<Id> = st.here.iter().filter(|(_, h)| h.work).map(|(id, _)| *id).collect();
        for id in ids {
            let path = self.work_path(id);
            match std::fs::metadata(&path) {
                Ok(m) => self.take_in(&mut st, id, &path, true, m.len()),
                Err(_) => st.set_here(id, |h| h.work = false),
            }
        }
        // New files without anything behind them.
        let empty: Vec<Id> = st.index.every().filter(|i| !i.is_up() && st.here.get(&i.id).is_none_or(|h| h.pending.is_none())).map(|i| i.id).collect();
        empty.into_iter().for_each(|id| st.index.forget(id));
    }

    pub fn work(&self, id: Id) -> Option<Arc<Work>> {
        self.works.lock().get(&id).cloned()
    }

    /// Puts `from` where `over` is, as programs do to save safely. The file
    /// keeps its identity, and the old content goes only once the new one is
    /// up.
    pub fn replace(&self, from: Id, over: Id) -> bool {
        if from == over {
            return true;
        }
        if self.work(from).is_some() || self.work(over).is_some() {
            // Still being written: the new file simply takes the place.
            self.commit(from, Duration::ZERO);
            self.commit(over, Duration::ZERO);
        }
        let mut c = self.change();
        let st = &mut *c.st;
        let (Some(a), Some(b)) = (st.index.get(from).cloned(), st.index.get(over).cloned()) else { return false };
        if a.is_dir() || b.is_dir() {
            return false;
        }
        let open = {
            let w = self.works.lock();
            w.contains_key(&from) || w.contains_key(&over)
        };
        if open {
            let (parent, name) = (b.parent, b.name.clone());
            drop(c);
            self.purge(&[over]);
            return self.move_as(from, parent, &name);
        }
        let taken = st.here.get(&from).and_then(|h| h.pending.clone());
        if let Some(old) = st.here.get(&over).and_then(|h| h.pending.clone()) {
            st.add_litter(old.content.parts.iter().map(|p| p.msg));
            self.forget_content(&old.content);
        }
        match taken {
            Some(mut p) => {
                // The label of a part that's up names the other file.
                if !p.content.parts.is_empty() {
                    st.add_litter(p.content.parts.drain(..).map(|p| p.msg).collect::<Vec<_>>());
                }
                p.going = None;
                if !b.is_up() {
                    let c = p.content.clone();
                    st.index.edit(over, false, |i| i.content = Some(c));
                }
                st.index.edit(over, false, |i| i.modified = a.modified);
                st.set_here(over, |h| h.pending = Some(p));
            }
            None => {
                let old = st.index.edit(over, true, |i| {
                    i.modified = a.modified;
                    std::mem::replace(&mut i.content, a.content.clone())
                });
                if let Some(old) = old.flatten() {
                    st.add_litter(old.parts.iter().map(|p| p.msg));
                    self.forget_content(&old);
                }
                st.set_here(over, |h| h.pending = None);
            }
        }
        st.set_here(from, |h| *h = Here::default());
        if a.is_up() {
            st.index.edit(from, true, |i| {
                i.dead = true;
                i.content = None;
            });
        } else {
            st.index.forget(from);
        }
        drop(c);
        if let Some(t) = self.ups.lock().remove(&from) {
            t.abort();
        }
        if let Some(t) = self.ups.lock().remove(&over) {
            t.abort();
        }
        self.go_up.notify_waiters();
        self.go_up.notify_one();
        true
    }

    pub(super) fn entry_changed(&self, id: Id) {
        let Some((parent, name)) = self.look(|ix| ix.get(id).map(|i| (i.parent, i.name.clone()))) else { return };
        if let Some(f) = self.on_entry.lock().as_ref() {
            f(parent, &name);
        }
    }
}
