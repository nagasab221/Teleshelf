//! Sending files up.

use super::*;
use crate::crypto::{self, BLOCK, BLOCK_PLAIN};
use crate::model::{Caption, Label, Part, Preview, TRAILER, aligned};
use crate::tg::{Error, Upload};
use std::fs::File;
use std::os::unix::fs::FileExt;
use tokio::task::JoinSet;

enum Stop {
    /// Deleted or replaced meanwhile.
    Gone,
    /// The file it's read from isn't what it was.
    Changed,
    Source(String),
    Remote(Error),
}

impl From<Error> for Stop {
    fn from(e: Error) -> Stop {
        Stop::Remote(e)
    }
}

/// Files below this don't wait behind large ones.
const SMALL: u64 = 24 << 20;
/// Of these, many go at once: they're posted together, ten at a time.
const TINY: u64 = 3 << 20;
pub(super) const LANES: usize = 16;

/// How adding went.
#[derive(Default)]
struct Added {
    new: u32,
    same: u32,
    bad: u32,
}

/// How often what's up is written down: that much is sent again after quitting.
const SAVE: Duration = Duration::from_millis(400);

impl Engine {
    /// Adds files and folders from this computer. They stay where they are and
    /// are read from there.
    pub fn add_paths(&self, parent: Id, paths: Vec<PathBuf>) {
        let e = self.arc();
        self.rt.spawn_blocking(move || {
            let mut n = Added::default();
            // One folder: it should be plain that this happens once.
            let copied = if let [p] = &paths[..] { Some(p.clone()).filter(|p| p.is_dir() && !e.is_synced(p)) } else { None };
            for p in paths {
                e.add(parent, &p, &mut n);
            }
            let copied = copied.and_then(|p| {
                let name = clean_name(&p.file_name()?.to_string_lossy())?;
                Some((e.look(|ix| ix.child(parent, &name).filter(|i| i.is_dir()).map(|i| i.id))?, p))
            });
            let skipped = n.bad;
            e.go_up.notify_waiters();
            e.go_up.notify_one();
            if skipped > 0 {
                e.say(format!("{skipped} {} couldn't be read and {} left out.", if skipped == 1 { "file" } else { "files" }, if skipped == 1 { "was" } else { "were" }));
            } else if let Some((id, path)) = copied.filter(|_| n.new + n.same > 0) {
                let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
                let text = if n.new == 0 { format!("All of {name} is on the shelf already. It isn't synced.") } else { format!("Copying {name} once. Later changes in it won't go up.") };
                *e.note.lock() = Some(Note { text, copied: Some((id, path)) });
                e.tell();
            } else if n.same > 0 {
                let files = |n: u32| if n == 1 { "1 file".to_string() } else { format!("{n} files") };
                e.say(match n.new {
                    0 if n.same == 1 => "That's on the shelf already.".to_string(),
                    0 => "Those are on the shelf already.".to_string(),
                    new => format!("Added {}. {} {} here already.", files(new), files(n.same), if n.same == 1 { "was" } else { "were" }),
                });
            }
        });
    }

    /// Returns how many couldn't be read.
    pub fn add_path(&self, parent: Id, path: &Path) -> u32 {
        let mut n = Added::default();
        self.add(parent, path, &mut n);
        n.bad
    }

    fn add(&self, parent: Id, path: &Path, n: &mut Added) {
        if self.add_one(parent, path, n).is_none() {
            n.bad += 1;
        }
    }

    fn add_one(&self, parent: Id, path: &Path, n: &mut Added) -> Option<()> {
        let name = path.file_name()?.to_string_lossy().into_owned();
        // Our own folder can't go into itself.
        if path.starts_with(&self.dir) || path.is_dir() && backup::shown().iter().any(|m| path.starts_with(m)) {
            return None;
        }
        let m = std::fs::metadata(path).ok()?;
        if m.is_dir() {
            if std::fs::symlink_metadata(path).is_ok_and(|m| m.is_symlink()) {
                return Some(());
            }
            let list = std::fs::read_dir(path).ok()?;
            let folder = {
                let mut c = self.change();
                c.st.index.folders(parent, &name)
            };
            let mut list: Vec<PathBuf> = list.flatten().map(|e| e.path()).collect();
            list.sort();
            list.iter().for_each(|p| self.add(folder, p, n));
            return Some(());
        }
        if !m.is_file() {
            return Some(());
        }
        File::open(path).ok()?;
        let stamp = Stamp::of(&m);
        let mut c = self.change();
        // The same file again, as when a folder is added a second time.
        if let Some(old) = clean_name(&name).and_then(|n| c.st.index.child(parent, &n))
            && !old.is_dir()
            && c.st.content(old.id).is_some_and(|c| c.size == stamp.size)
            && old.modified == stamp.millis()
        {
            // Good to know where it is.
            if let Some(sid) = old.content.as_ref().filter(|c| c.is_up()).map(|c| c.sid) {
                c.st.set_origin(sid, path, stamp);
                self.near.lock().insert(sid);
            }
            n.same += 1;
            return Some(());
        }
        let content = Content::new(stamp.size, self.part_blocks);
        let mut i = c.st.index.new_item(parent, &name, Some(content.clone()));
        i.modified = stamp.millis();
        let id = c.st.index.put(i, false);
        c.st.set_here(id, |h| h.pending = Some(Pending { content, source: Source::File { path: path.into(), stamp }, going: None, queued: now(), paused: false, failed: None, from: 0 }));
        drop(c);
        self.entry_changed(id);
        n.new += 1;
        Some(())
    }

    pub(super) async fn run_uploads(self: Arc<Self>, lane: usize) {
        let mut ready = self.ready.subscribe();
        if ready.wait_for(|r| *r).await.is_err() {
            return;
        }
        loop {
            let woken = self.go_up.notified();
            let Some(id) = self.next_upload(lane) else {
                tokio::select! {
                    _ = woken => {}
                    _ = tokio::time::sleep(Duration::from_secs(15)) => {}
                }
                continue;
            };
            let e = self.clone();
            let task = tokio::spawn(async move { e.upload(id).await });
            self.ups.lock().insert(id, task.abort_handle());
            self.tell();
            let r = task.await;
            self.ups.lock().remove(&id);
            match r {
                Ok(Ok(())) => self.go_list.notify_one(),
                // Paused or deleted.
                Err(_) | Ok(Err(Stop::Gone)) => {}
                Ok(Err(Stop::Changed)) => self.start_over(id),
                Ok(Err(Stop::Source(why))) => self.fail(id, why),
                Ok(Err(Stop::Remote(err))) => {
                    self.fail(id, explain(&err));
                    if matches!(err, Error::Trouble(_)) {
                        // The same for every file; the window says what to do.
                        tokio::time::sleep(Duration::from_secs(30)).await;
                        self.retry(id);
                    }
                }
            }
            self.tell();
        }
    }

    fn next_upload(&self, lane: usize) -> Option<Id> {
        if self.paused.load(Relaxed) {
            return None;
        }
        let mut st = self.st.lock();
        let ups = self.ups.lock();
        let works = self.works.lock();
        let free = |id: &Id, p: &Pending| !p.paused && p.failed.is_none() && !ups.contains_key(id) && !works.contains_key(id);
        let ready: Vec<(i64, Id, u64)> = st.here.iter().filter_map(|(id, h)| h.pending.as_ref().filter(|p| free(id, p)).map(|p| (p.queued, *id, p.content.size))).filter(|(_, id, _)| !st.index.in_trash(*id)).collect();
        // The second lane is for small files while the first has a large one,
        // the others are for tiny ones only.
        let big_busy = ups.keys().any(|id| st.content(*id).is_some_and(|c| c.size > SMALL));
        let next = ready.into_iter().filter(|r| lane == 0 || r.2 <= TINY || (lane == 1 && (!big_busy || r.2 <= SMALL))).min()?.1;
        // Between the lanes: taken as of now.
        drop((ups, works));
        let from = self.top();
        st.set_here(next, |h| h.pending.iter_mut().filter(|p| p.from == 0).for_each(|p| p.from = from.max(1)));
        self.ups.lock().insert(next, tokio::spawn(async {}).abort_handle());
        Some(next)
    }

    pub(super) fn top(&self) -> i32 {
        match &self.remote {
            Remote::Tg(t) => t.top.load(Relaxed),
            #[cfg(any(test, debug_assertions))]
            Remote::Fake(f) => f.ids().last().copied().unwrap_or(0),
        }
    }

    fn fail(&self, id: Id, why: String) {
        self.st.lock().set_here(id, |h| h.pending.iter_mut().for_each(|p| p.failed = Some(why.clone())));
    }

    /// The file changed on the disk: take it as it is now.
    fn start_over(&self, id: Id) {
        let mut st = self.st.lock();
        let Some(p) = st.here.get(&id).and_then(|h| h.pending.clone()) else { return };
        let Source::File { path, .. } = &p.source else { return };
        let Ok(m) = std::fs::metadata(path) else {
            let why = format!("{} is no longer there.", path.display());
            st.set_here(id, |h| h.pending.iter_mut().for_each(|p| p.failed = Some(why.clone())));
            return;
        };
        let stamp = Stamp::of(&m);
        let content = Content::new(stamp.size, self.part_blocks);
        let old: Vec<i32> = p.content.parts.iter().map(|p| p.msg).collect();
        let source = Source::File { path: path.clone(), stamp };
        self.forget_content(&p.content);
        st.add_litter(old);
        if st.index.get(id).is_some_and(|i| !i.is_up()) {
            let c = content.clone();
            st.index.edit(id, false, |i| i.content = Some(c));
        }
        st.index.edit(id, false, |i| i.modified = stamp.millis());
        st.set_here(id, |h| h.pending = Some(Pending { content, source, going: None, ..p }));
        self.backups.restamp(id, stamp);
    }

    fn pending(&self, id: Id) -> Result<Pending, Stop> {
        self.st.lock().here.get(&id).and_then(|h| h.pending.clone()).ok_or(Stop::Gone)
    }

    /// Changes what's pending, unless it was replaced meanwhile.
    fn with_pending<R>(&self, id: Id, sid: Id, f: impl FnOnce(&mut Pending) -> R) -> Result<R, Stop> {
        let mut st = self.st.lock();
        if st.here.get(&id).and_then(|h| h.pending.as_ref()).is_none_or(|p| p.content.sid != sid) {
            return Err(Stop::Gone);
        }
        let mut r = None;
        st.set_here(id, |h| r = h.pending.as_mut().map(f));
        r.ok_or(Stop::Gone)
    }

    pub(super) fn source_path(&self, p: &Pending) -> PathBuf {
        match &p.source {
            Source::Cache => self.cache.path(p.content.sid),
            Source::File { path, .. } => path.clone(),
        }
    }

    async fn upload(self: Arc<Self>, id: Id) -> Result<(), Stop> {
        let p = self.pending(id)?;
        let sid = p.content.sid;
        if p.content.parts.is_empty() && p.going.is_none() {
            self.prepare(id, &p).await?;
        }
        let mut again = 0;
        loop {
            let p = self.pending(id)?;
            if p.content.sid != sid {
                return Err(Stop::Gone);
            }
            let n = p.content.parts.len() as u32;
            if n == p.content.part_count() {
                return self.finish(id, sid);
            }
            match self.upload_part(id, &p, n).await {
                Ok(part) => {
                    self.with_pending(id, sid, |p| {
                        p.content.parts.push(part);
                        p.going = None;
                    })?;
                    again = 0;
                    self.tell();
                }
                // Telegram keeps blocks for some hours only.
                Err(Stop::Remote(Error::Rpc(e))) if again < 3 && (e.name.starts_with("FILE_PART") || e.is("FILE_ID_INVALID") || e.is("MEDIA_EMPTY")) => {
                    again += 1;
                    self.with_pending(id, sid, |p| p.going = None)?;
                }
                Err(e) => return Err(e),
            }
        }
    }

    /// Looks at the file and makes its preview.
    async fn prepare(&self, id: Id, p: &Pending) -> Result<(), Stop> {
        let (path, to) = (self.source_path(p), self.thumb_path(p.content.sid));
        let name = self.look(|ix| ix.get(id).map(|i| i.name.clone())).ok_or(Stop::Gone)?;
        if let Source::File { path, stamp } = &p.source {
            match std::fs::metadata(path) {
                Ok(m) if Stamp::of(&m) == *stamp => {}
                Ok(_) => return Err(Stop::Changed),
                Err(e) => return Err(Stop::Source(format!("{}: {}", path.display(), plain(&e)))),
            }
        }
        let facts = tokio::task::spawn_blocking(move || {
            let (picture, facts) = crate::media::look(&path, &name);
            if let Some(b) = picture {
                let _ = std::fs::write(to, b);
            }
            facts
        })
        .await
        .unwrap_or_default();
        self.with_pending(id, p.content.sid, |p| p.content.facts = facts)
    }

    async fn upload_part(self: &Arc<Self>, id: Id, p: &Pending, n: u32) -> Result<Part, Stop> {
        let c = &p.content;
        let len = c.part_len(n);
        // What's in the document: the sealed blocks, the preview, the trailer.
        let preview = if n == 0 { std::fs::read(self.thumb_path(c.sid)).ok().map(|b| crypto::seal(&c.key, b"preview", &b)) } else { None };
        let mut end = aligned(crypto::sealed_len(len));
        let place = preview.as_ref().map(|b| {
            let at = end;
            end = aligned(at + b.len() as u64);
            Preview { at, len: b.len() as u32 }
        });
        let bytes = end + TRAILER as u64;
        let data_blocks = len.div_ceil(BLOCK_PLAIN as u64).max(1);
        // Put together at the very end, as the trailer has the checksum.
        let tail = data_blocks - 1;

        let going = match &p.going {
            Some(g) if g.up.bytes == bytes => g.clone(),
            _ => {
                let up = Upload { file: i64::from_le_bytes(crypto::random()), bytes };
                Going { done: vec![0; (up.blocks() as usize).div_ceil(8)], up, random: i64::from_le_bytes(crypto::random()) }
            }
        };
        self.with_pending(id, c.sid, |p| p.going = Some(going.clone()))?;
        let up = going.up.clone();

        // One reader goes through the part in order, for the checksum; what's
        // up already is only read.
        let (tx, mut rx) = tokio::sync::mpsc::channel::<(u64, Vec<u8>)>(6);
        let (path, stamp, done) = (self.source_path(p), if let Source::File { stamp, .. } = &p.source { Some(*stamp) } else { None }, going.done.clone());
        let start = n as u64 * c.part_plain();
        let reader = tokio::task::spawn_blocking(move || -> Result<[u8; 32], Stop> {
            let bad = |e: std::io::Error| Stop::Source(format!("{}: {}", path.display(), plain(&e)));
            let f = File::open(&path).map_err(bad)?;
            let same = |f: &File| -> Result<(), Stop> {
                match stamp {
                    Some(s) if Stamp::of(&f.metadata().map_err(bad)?) != s => Err(Stop::Changed),
                    _ => Ok(()),
                }
            };
            same(&f)?;
            let mut h = blake3::Hasher::new();
            for b in 0..data_blocks {
                let at = b * BLOCK_PLAIN as u64;
                let mut buf = vec![0; (len - at).min(BLOCK_PLAIN as u64) as usize];
                f.read_exact_at(&mut buf, start + at).map_err(|e| if e.kind() == std::io::ErrorKind::UnexpectedEof && stamp.is_some() { Stop::Changed } else { bad(e) })?;
                h.update(&buf);
                let is_up = b < tail && done[b as usize / 8] >> (b % 8) & 1 == 1;
                if !is_up && tx.blocking_send((b, buf)).is_err() {
                    return Err(Stop::Gone);
                }
                if b % 64 == 0 {
                    same(&f)?;
                }
            }
            same(&f)?;
            Ok(h.finalize().into())
        });

        let mut set: JoinSet<Result<i32, Error>> = JoinSet::new();
        let mut last = vec![];
        let mut unsaved: Vec<i32> = vec![];
        let mut saved = Instant::now();
        let first = start / BLOCK_PLAIN as u64;
        while let Some((b, plain)) = rx.recv().await {
            let (key, sid) = (c.key.clone(), c.sid);
            if b == tail {
                last = plain;
                continue;
            }
            self.send_block(&mut set, &up, b as i32, move || crypto::seal_block(&key, &sid.0, first + b, &plain)).await;
            while let Some(r) = set.try_join_next() {
                unsaved.push(r.map_err(|_| Stop::Gone)??);
            }
            if saved.elapsed() > SAVE {
                self.note_done(id, c.sid, &mut unsaved)?;
                saved = Instant::now();
            }
        }
        drop(rx);
        let hash = reader.await.map_err(|_| Stop::Gone)??;

        let (path, item) = self.look(|ix| (ix.path(id), ix.get(id).cloned()));
        let item = item.ok_or(Stop::Gone)?;
        let path = if item.parent == Id::OWN { format!("{}/{path}", list::OWN_PATH) } else { path };
        let label = Label { id, sid: c.sid, made: c.made, part: n, size: c.size, part_blocks: c.part_blocks, key: c.key.0, hash, modified: item.modified, added: item.added, preview: place, facts: c.facts, path, cut: false };
        let mut rest = crypto::seal_block(&c.key, &c.sid.0, first + tail, &last);
        let base = tail * BLOCK as u64;
        if let (Some(p), Some(b)) = (place, preview) {
            rest.resize((p.at - base) as usize, 0);
            rest.extend(b);
        }
        rest.resize((bytes - TRAILER as u64 - base) as usize, 0);
        rest.extend(label.trailer(&self.label_key));
        for (i, chunk) in rest.chunks(BLOCK).enumerate() {
            let chunk = chunk.to_vec();
            self.send_block(&mut set, &up, (tail + i as u64) as i32, move || chunk).await;
        }
        while let Some(r) = set.join_next().await {
            unsaved.push(r.map_err(|_| Stop::Gone)??);
            if saved.elapsed() > SAVE {
                self.note_done(id, c.sid, &mut unsaved)?;
                saved = Instant::now();
            }
        }
        self.note_done(id, c.sid, &mut unsaved)?;

        // Telegram, and whoever looks into the channel, sees a random name.
        let name = format!("{:016x}.shelf", up.file as u64);
        let m = self.remote.send(&up, &name, &Caption::File(label).text(&self.label_key), going.random).await?;
        match &m.doc {
            Some(d) if d.size == bytes => Ok(Part { msg: m.id, bytes, hash }),
            _ => {
                self.st.lock().add_litter([m.id]);
                Err(Stop::Remote(Error::Odd("a part arrived with the wrong size".into())))
            }
        }
        .inspect(|_| {
            if let Some(p) = place {
                let _ = self.with_pending(id, c.sid, |x| x.content.preview = Some(p));
            }
        })
    }

    async fn send_block(self: &Arc<Self>, set: &mut JoinSet<Result<i32, Error>>, up: &Upload, n: i32, make: impl FnOnce() -> Vec<u8> + Send + 'static) {
        let permit = self.up_lane.clone().acquire_owned().await.expect("never closed");
        let (e, up) = (self.clone(), up.clone());
        set.spawn(async move {
            let _p = permit;
            let b = make();
            let len = b.len();
            e.up_rate.take(len).await;
            e.remote.upload_block(&up, n, b).await?;
            e.up.add(len);
            Ok(n)
        });
    }

    fn note_done(&self, id: Id, sid: Id, blocks: &mut Vec<i32>) -> Result<(), Stop> {
        if blocks.is_empty() {
            return Ok(());
        }
        self.with_pending(id, sid, |p| {
            if let Some(g) = &mut p.going {
                blocks.drain(..).for_each(|n| g.done[n as usize / 8] |= 1 << (n % 8));
            }
        })?;
        self.tell();
        Ok(())
    }

    /// All parts are there: now it counts.
    fn finish(&self, id: Id, sid: Id) -> Result<(), Stop> {
        let mut c = self.change();
        let Some(p) = c.st.here.get(&id).and_then(|h| h.pending.clone()).filter(|p| p.content.sid == sid) else { return Err(Stop::Gone) };
        let size = p.content.size;
        let from = if let Source::File { path, stamp } = &p.source {
            c.st.set_origin(sid, path, *stamp);
            self.near.lock().insert(sid);
            Some(path.clone())
        } else {
            None
        };
        let mut content = p.content;
        content.parts.shrink_to_fit();
        let old = c.st.index.edit(id, true, |i| i.content.replace(content)).flatten();
        if let Some(old) = old.filter(|o| o.sid != sid) {
            c.st.add_litter(old.parts.iter().map(|p| p.msg));
            self.forget_content(&old);
        }
        c.st.set_here(id, |h| h.pending = None);
        c.st.done_one(size);
        drop(c);
        self.offer_small(id, from);
        Ok(())
    }
}

/// What went wrong with a file, in few words.
pub(super) fn plain(e: &std::io::Error) -> String {
    use std::io::ErrorKind::*;
    match e.kind() {
        NotFound => "it's no longer there".into(),
        PermissionDenied => "it may not be read".into(),
        StorageFull => "the disk is full".into(),
        _ => e.to_string(),
    }
}
