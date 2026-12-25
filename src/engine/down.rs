//! Bringing files down: pieces for someone reading, or whole files.

use super::*;
use crate::cache::Blob;
use crate::crypto::{self, BLOCK, BLOCK_PLAIN};
use crate::model::{Preview, aligned};
use crate::tg::{Error, Patience};
use tokio::task::JoinSet;
use std::fs::File;
use crate::os::FileExt;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum GetKind {
    /// Save a copy somewhere on this computer.
    Copy { to: PathBuf },
    /// Keep it in the cache for good.
    Keep,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Get {
    pub no: u64,
    pub id: Id,
    pub content: Content,
    pub kind: GetKind,
    pub queued: i64,
    pub failed: Option<String>,
    /// Blocks that are in the unfinished copy.
    pub(super) bits: Vec<u8>,
    #[serde(skip)]
    pub done: u64,
    #[serde(skip)]
    pub active: bool,
}

#[derive(Debug, Clone)]
pub enum ReadError {
    Offline,
    /// Not there, or not what it should be.
    Lost(String),
    Disk(String),
}

impl std::fmt::Display for ReadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ReadError::Offline => f.write_str("no connection to Telegram"),
            ReadError::Lost(s) | ReadError::Disk(s) => f.write_str(s),
        }
    }
}

impl From<Error> for ReadError {
    fn from(e: Error) -> ReadError {
        match e {
            Error::Offline(_) => ReadError::Offline,
            e => ReadError::Lost(e.to_string()),
        }
    }
}

impl Engine {
    /// Right after the start the bot isn't connected yet.
    async fn joined(&self, patience: Patience) -> Result<(), ReadError> {
        let began = Instant::now();
        let mut joined = self.joined.subscribe();
        while !*joined.borrow_and_update() {
            // Nothing that waiting would help with, such as a bot thrown out.
            if let Some(why) = self.restore.lock().as_ref().and_then(|r| r.problem.clone()) {
                return Err(ReadError::Lost(why));
            }
            if matches!(patience, Patience::For(d) if began.elapsed() >= d) {
                return Err(ReadError::Offline);
            }
            let _ = tokio::time::timeout(Duration::from_millis(200), joined.changed()).await;
        }
        Ok(())
    }

    /// One block, straight from the channel.
    pub(super) async fn fetch(&self, c: &Content, block: u64, patience: Patience) -> Result<Vec<u8>, ReadError> {
        self.fetch_in(c, block, patience, BLOCK, &|_| {}).await
    }

    /// The same in pieces of `step` bytes, side by side, telling of each.
    async fn fetch_in(&self, c: &Content, block: u64, patience: Patience, step: usize, told: &(dyn Fn(usize) + Sync)) -> Result<Vec<u8>, ReadError> {
        let part = (block / c.part_blocks as u64) as usize;
        let Some(p) = c.parts.get(part) else { return Err(ReadError::Lost("it isn't in the channel yet".into())) };
        if !c.is_sealed() {
            return self.fetch_plain(c, p.msg, block, patience, step, told).await;
        }
        let at = (block % c.part_blocks as u64) * BLOCK as u64;
        let len = crypto::sealed_len(c.block_len(block) as u64) as usize;
        self.joined(patience).await?;
        self.down_rate.take(len).await;
        for again in [false, true] {
            let pieces = (0..len).step_by(step).map(|from| async move {
                let b = self.remote.read(p.msg, at + from as u64, step.min(len - from), patience).await?;
                self.down.add(b.len());
                told(b.len());
                Ok::<_, Error>(b)
            });
            let b = join_all(pieces.collect()).await.into_iter().collect::<Result<Vec<_>, _>>()?.concat();
            match crypto::open_block(&c.key, &c.sid.0, block, &b) {
                Ok(b) => return Ok(b),
                Err(_) if !again => {}
                Err(e) => return Err(ReadError::Lost(e.to_string())),
            }
        }
        unreachable!()
    }

    /// The same of a file that isn't sealed. Its blocks don't lie where
    /// Telegram's do, so there's a little too much at both ends.
    async fn fetch_plain(&self, c: &Content, msg: i32, block: u64, patience: Patience, step: usize, told: &(dyn Fn(usize) + Sync)) -> Result<Vec<u8>, ReadError> {
        let (at, len) = (block * BLOCK_PLAIN as u64, c.block_len(block));
        if len == 0 {
            return Ok(vec![]);
        }
        self.joined(patience).await?;
        self.down_rate.take(len).await;
        let (end, step) = (at + len as u64, step as u64);
        // Up to the next full `step`, as a read mustn't go across a megabyte.
        let mut cuts = vec![at - at % 4096];
        while let Some(&from) = cuts.last().filter(|f| **f < end) {
            cuts.push((from - from % step + step).min(end));
        }
        let pieces = cuts.windows(2).map(|w| async move {
            let (from, to) = (w[0], w[1]);
            let mut b = self.remote.read(msg, from, (to - from) as usize, patience).await?;
            self.down.add(b.len());
            b.drain(..(at.saturating_sub(from) as usize).min(b.len()));
            told(b.len());
            Ok::<_, Error>(b)
        });
        let b = join_all(pieces.collect()).await.into_iter().collect::<Result<Vec<_>, _>>()?.concat();
        if b.len() == len { Ok(b) } else { Err(ReadError::Lost("it's shorter in the channel than it should be".into())) }
    }

    /// One block into the cache, once, however many want it.
    pub(super) async fn need(&self, c: &Content, blob: &Blob, block: u64, lane: &Semaphore, patience: Patience) -> Result<(), ReadError> {
        self.need_in(c, blob, block, lane, patience, BLOCK, &|_| {}).await
    }

    #[allow(clippy::too_many_arguments)]
    async fn need_in(&self, c: &Content, blob: &Blob, block: u64, lane: &Semaphore, patience: Patience, step: usize, told: &(dyn Fn(usize) + Sync)) -> Result<(), ReadError> {
        if blob.has(block) {
            return Ok(());
        }
        let key = (c.sid, block);
        let turn = self.asking.lock().entry(key).or_default().clone();
        let r = async {
            let _one = turn.lock().await;
            if blob.has(block) {
                return Ok(());
            }
            let _p = lane.acquire().await.expect("never closed");
            let near = || {
                let mut b = vec![0; c.block_len(block)];
                File::open(self.origin(c)?).and_then(|f| f.read_exact_at(&mut b, block * BLOCK_PLAIN as u64)).ok().map(|_| b)
            };
            let b = match near() {
                Some(b) => b,
                None => self.fetch_in(c, block, patience, step, told).await?,
            };
            blob.put(block, &b).map_err(|e| ReadError::Disk(super::up::plain(&e)))
        }
        .await;
        let mut asking = self.asking.lock();
        if asking.get(&key).is_some_and(|t| Arc::strong_count(t) <= 2) {
            asking.remove(&key);
        }
        r
    }

    /// Part of a file, from wherever it is. Shorter at the end of the file.
    pub async fn read(&self, id: Id, at: u64, len: usize, patience: Duration) -> Result<Vec<u8>, ReadError> {
        if let Some(w) = self.works.lock().get(&id).cloned() {
            return w.read(at, len).map_err(|e| ReadError::Disk(super::up::plain(&e)));
        }
        let (c, source) = {
            let st = self.st.lock();
            match st.here.get(&id).and_then(|h| h.pending.as_ref()) {
                Some(p) => (p.content.clone(), Some(p.source.clone())),
                None => (st.index.get(id).and_then(|i| i.content.clone()).ok_or(ReadError::Lost("it's gone".into()))?, None),
            }
        };
        let len = (c.size.saturating_sub(at)).min(len as u64) as usize;
        if len == 0 {
            return Ok(vec![]);
        }
        let mut buf = vec![0; len];
        if let Some(Source::File { path, .. }) = &source {
            File::open(path).and_then(|f| f.read_exact_at(&mut buf, at)).map_err(|e| ReadError::Disk(super::up::plain(&e)))?;
            return Ok(buf);
        }
        let (first, last) = (at / BLOCK_PLAIN as u64, (at + len as u64 - 1) / BLOCK_PLAIN as u64);
        // The original, unless it's in the cache anyway.
        if !self.cache.peek(c.sid, c.size).is_some_and(|x| (first..=last).all(|b| x.has(b)))
            && let Some(p) = self.origin(&c)
            && File::open(p).and_then(|f| f.read_exact_at(&mut buf, at)).is_ok()
        {
            return Ok(buf);
        }
        self.read_cached(&c, at, len, patience).await
    }

    /// The same through the cache, which has it afterwards.
    pub(super) async fn read_cached(&self, c: &Content, at: u64, len: usize, patience: Duration) -> Result<Vec<u8>, ReadError> {
        let len = (c.size.saturating_sub(at)).min(len as u64) as usize;
        if len == 0 {
            return Ok(vec![]);
        }
        let mut buf = vec![0; len];
        let blob = self.cache.get(c.sid, c.size).map_err(|e| ReadError::Disk(super::up::plain(&e)))?;
        let (first, last) = (at / BLOCK_PLAIN as u64, (at + len as u64 - 1) / BLOCK_PLAIN as u64);
        blob.at.store(last, Relaxed);
        let mut wanted = vec![];
        for b in first..=last {
            if !blob.has(b) {
                wanted.push(self.need(c, &blob, b, &self.fast, Patience::For(patience)));
            }
        }
        for r in join_all(wanted).await {
            r?;
        }
        blob.read(at, &mut buf).map_err(|e| ReadError::Disk(super::up::plain(&e)))?;
        Ok(buf)
    }

    /// Gets `count` blocks from `block` on before they're asked for.
    pub fn ahead(&self, id: Id, block: u64, count: u64) {
        let c = {
            let st = self.st.lock();
            if st.here.get(&id).is_some_and(|h| h.pending.is_some()) {
                return;
            }
            let Some(c) = st.index.get(id).and_then(|i| i.content.clone()) else { return };
            c
        };
        if self.is_near(c.sid) {
            return;
        }
        let Ok(blob) = self.cache.get(c.sid, c.size) else { return };
        for b in block..(block + count).min(c.block_count()) {
            if blob.has(b) || self.asking.lock().get(&(c.sid, b)).is_some_and(|t| Arc::strong_count(t) > 1) {
                continue;
            }
            let (e, c, blob) = (self.arc(), c.clone(), blob.clone());
            self.rt.spawn(async move {
                // Not worth it any more if the reader has gone elsewhere.
                if blob.at.load(Relaxed).abs_diff(b) > 64 {
                    return;
                }
                let _ = e.need(&c, &blob, b, &e.fast, Patience::For(Duration::from_secs(20))).await;
            });
        }
    }

    /// Brings the rest of a file here while it's being used, first what comes
    /// after the last place that was read. Stops when it's dropped.
    pub async fn fill(self: Arc<Self>, id: Id) {
        let Some(c) = self.content(id).filter(Content::is_up) else { return };
        if self.origin(&c).is_some() {
            return;
        }
        let Ok(blob) = self.cache.get(c.sid, c.size) else { return };
        let all = c.block_count();
        let mut going: JoinSet<(u64, bool)> = JoinSet::new();
        let mut asked = std::collections::HashSet::new();
        while !blob.is_whole() {
            while going.len() < 4 {
                let from = blob.at.load(Relaxed);
                let Some(b) = (from..all).chain(0..from).find(|b| !blob.has(*b) && !asked.contains(b)) else { break };
                asked.insert(b);
                let (e, c, blob) = (self.clone(), c.clone(), blob.clone());
                going.spawn(async move { (b, e.need(&c, &blob, b, &e.fast, Patience::For(Duration::from_secs(60))).await.is_ok()) });
            }
            let Some(Ok((b, ok))) = going.join_next().await else { return };
            if !ok {
                asked.remove(&b);
                tokio::time::sleep(Duration::from_secs(2)).await;
            }
        }
    }

    /// Whether this part of a file can be read without the channel.
    pub fn holds(&self, id: Id, at: u64, len: usize) -> bool {
        if self.works.lock().contains_key(&id) || self.st.lock().here.get(&id).is_some_and(|h| h.pending.is_some()) {
            return true;
        }
        let Some(c) = self.content(id) else { return true };
        let len = c.size.saturating_sub(at).min(len as u64);
        len == 0 || self.is_near(c.sid) || self.cache.peek(c.sid, c.size).is_some_and(|b| (at / BLOCK_PLAIN as u64..=(at + len - 1) / BLOCK_PLAIN as u64).all(|n| b.has(n)))
    }

    /// Whether all of a file can be read without the channel.
    pub fn is_here(&self, id: Id) -> bool {
        self.works.lock().contains_key(&id) || self.marks(&[id])[0].here || self.size(id) == 0
    }

    /// A copy for another program to look at, where there's no folder to open
    /// it from. It can't be written to, so that nobody works on it in vain.
    /// Those from before go, unless they're still open.
    pub async fn hand_out(&self, id: Id, dir: PathBuf) -> Result<PathBuf, String> {
        let name = self.look(|ix| ix.get(id).map(|i| i.name.clone())).ok_or("it's gone")?;
        self.bring(id, |_| {}).await.map_err(|e| e.to_string())?;
        let disk = |e: std::io::Error| super::up::plain(&e);
        let to = dir.join(&Id::new().hex()[..8]);
        let p = to.join(&*crate::os::disk_name(&name));
        tokio::task::spawn_blocking(move || {
            for d in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
                for f in std::fs::read_dir(d.path()).into_iter().flatten().flatten() {
                    if let Ok(m) = f.metadata() {
                        let mut r = m.permissions();
                        #[allow(clippy::permissions_set_readonly_false)]
                        r.set_readonly(false);
                        let _ = std::fs::set_permissions(f.path(), r);
                    }
                    let _ = std::fs::remove_file(f.path());
                }
                let _ = std::fs::remove_dir(d.path());
            }
        })
        .await
        .expect("tidying doesn't panic");
        std::fs::create_dir_all(&to).map_err(disk)?;
        let f = File::create(&p).map_err(disk)?;
        // Read like any other time, as what was here a moment ago may not be.
        let mut at = 0;
        loop {
            let b = self.read(id, at, 8 * BLOCK_PLAIN, Duration::from_secs(90)).await.map_err(|e| e.to_string())?;
            if b.is_empty() {
                break;
            }
            f.write_all_at(&b, at).map_err(disk)?;
            at += b.len() as u64;
        }
        let mut r = f.metadata().map_err(disk)?.permissions();
        r.set_readonly(true);
        let _ = f.set_permissions(r);
        Ok(p)
    }

    /// Brings a whole file here because someone's waiting for it, and tells
    /// of every bit that arrives. Small pieces, so that a slow line moves too.
    pub async fn bring(&self, id: Id, told: impl Fn(usize) + Sync) -> Result<(), ReadError> {
        if self.is_here(id) {
            return Ok(());
        }
        let c = self.content(id).ok_or(ReadError::Lost("it's gone".into()))?;
        if self.origin(&c).is_some() {
            return Ok(());
        }
        let blob = self.cache.get(c.sid, c.size).map_err(|e| ReadError::Disk(super::up::plain(&e)))?;
        let (c, blob, told) = (&c, &*blob, &told);
        let (step, wide) = if c.size <= 32 << 20 { (128 << 10, 2) } else { (256 << 10, 4) };
        each_block((0..c.block_count()).filter(|b| !blob.has(*b)), wide, |b| async move { self.need_in(c, blob, b, &self.fast, Patience::Endless, step, told).await }).await?;
        blob.save_map();
        Ok(())
    }

    /// All of a file, in memory.
    pub async fn whole(&self, id: Id) -> Result<Vec<u8>, ReadError> {
        let size = self.size(id);
        let mut b = Vec::with_capacity(size as usize);
        while (b.len() as u64) < size {
            let p = self.read(id, b.len() as u64, 8 * BLOCK_PLAIN, Duration::from_secs(60)).await?;
            if p.is_empty() {
                break;
            }
            b.extend_from_slice(&p);
        }
        Ok(b)
    }

    /// How many bytes of a file are on this computer, and how many it has.
    pub fn here(&self, id: Id) -> (u64, u64) {
        let Some(c) = self.content(id) else { return (0, 0) };
        let going = self.st.lock().here.get(&id).is_some_and(|h| h.pending.is_some());
        (if going || self.is_near(c.sid) { c.size } else { self.cached(id) }, c.size)
    }
    /// How many of its bytes are in the cache.
    pub fn cached(&self, id: Id) -> u64 {
        self.content(id).and_then(|c| self.cache.peek(c.sid, c.size)).map_or(0, |b| b.held())
    }

    /// The preview picture of a file, if it has one and it can be had.
    pub async fn thumb(&self, id: Id) -> Option<Vec<u8>> {
        let c = self.content(id)?;
        let path = self.thumb_path(c.sid);
        if let Ok(b) = std::fs::read(&path) {
            return Some(b);
        }
        let msg = c.parts.first().map(|p| p.msg);
        let Some(Preview { at, len }) = c.preview else {
            let theirs = if c.is_sealed() { None } else { self.their_thumb(&c, msg?).await? };
            return if theirs.is_some() { theirs } else { self.own_thumb(id, &c).await };
        };
        let msg = msg?;
        self.joined(Patience::For(Duration::from_secs(60))).await.ok()?;
        let _p = self.slow.acquire().await.ok()?;
        let mut sealed = vec![];
        // A read mustn't go across a full megabyte.
        while (sealed.len() as u64) < len as u64 {
            let from = at + sealed.len() as u64;
            let n = (BLOCK as u64 - from % BLOCK as u64).min(aligned(len as u64 - sealed.len() as u64));
            let b = self.remote.read(msg, from, n as usize, Patience::For(Duration::from_secs(30))).await.ok()?;
            if b.is_empty() {
                return None;
            }
            sealed.extend(b);
        }
        sealed.truncate(len as usize);
        let b = crypto::open(&c.key, b"preview", &sealed).ok()?;
        let _ = std::fs::write(path, &b);
        Some(b)
    }

    /// The one Telegram made. Inside, `None` if it didn't; outside, if it
    /// can't be told now.
    async fn their_thumb(&self, c: &Content, msg: i32) -> Option<Option<Vec<u8>>> {
        if self.no_theirs.lock().contains(&c.sid) {
            return Some(None);
        }
        let p = Patience::For(Duration::from_secs(30));
        self.joined(p).await.ok()?;
        let _p = self.slow.acquire().await.ok()?;
        let b = self.remote.preview(msg, p).await.ok()?.filter(|b| !b.is_empty());
        match &b {
            Some(b) => {
                let _ = std::fs::write(self.thumb_path(c.sid), b);
            }
            None => {
                self.no_theirs.lock().insert(c.sid);
            }
        }
        Some(b)
    }

    /// Files that went up before their kind had previews get one here, if the
    /// file is on this computer.
    async fn own_thumb(&self, id: Id, c: &Content) -> Option<Vec<u8>> {
        let name = self.look(|ix| ix.get(id).map(|i| i.name.clone()))?;
        if !crate::media::has_pages(&name) || self.no_thumb.lock().contains(&c.sid) {
            return None;
        }
        let from = match self.cache.peek(c.sid, c.size).filter(|b| b.is_whole()) {
            Some(_) => self.cache.path(c.sid),
            None => self.origin(c)?,
        };
        let _one = self.drawing.acquire().await.ok()?;
        let b = tokio::task::spawn_blocking(move || crate::media::look(&from, &name).0).await.ok()?;
        match &b {
            Some(b) => {
                let _ = std::fs::write(self.thumb_path(c.sid), b);
            }
            // Once is enough.
            None => {
                self.no_thumb.lock().insert(c.sid);
            }
        }
        b
    }

    // ---- whole files ----

    /// Saves copies into a folder of this computer, with everything in them.
    pub fn save_copies(&self, ids: &[Id], folder: &Path) {
        let mut st = self.st.lock();
        let mut jobs = vec![];
        for &id in ids {
            let Some(top) = st.index.get(id) else { continue };
            let above = st.index.chain(top.parent).len();
            for at in st.index.below(id) {
                let Some(i) = st.index.get(at) else { continue };
                let chain = st.index.chain(at);
                let to = chain[above..].iter().fold(folder.to_path_buf(), |p, i| p.join(&*crate::os::disk_name(&i.name)));
                if i.is_dir() {
                    let _ = std::fs::create_dir_all(&to);
                    continue;
                }
                if let Some(c) = st.content(at) {
                    jobs.push((at, c.clone(), to));
                }
            }
        }
        for (id, content, to) in jobs {
            // Never over something that's there, or on its way there.
            let taken = |p: &Path| p.exists() || st.gets.iter().any(|g| matches!(&g.kind, GetKind::Copy { to } if same_place(to, p)));
            let to = if taken(&to) {
                let (stem, end) = (to.file_stem().unwrap_or_default().to_string_lossy().into_owned(), to.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default());
                (2..).map(|n| to.with_file_name(format!("{stem} ({n}){end}"))).find(|p| !taken(p)).expect("there are enough numbers")
            } else {
                to
            };
            st.add_get(id, content, GetKind::Copy { to });
        }
        st.save_gets();
        drop(st);
        self.go_down.notify_waiters();
        self.go_down.notify_one();
        self.tell();
    }

    /// Keeps files, or everything in folders, on this computer.
    pub fn set_keep(&self, ids: &[Id], keep: bool) {
        let mut st = self.st.lock();
        let all: Vec<Id> = ids.iter().flat_map(|id| st.index.below(*id)).collect();
        for id in all {
            if st.index.get(id).is_none_or(Item::is_dir) {
                continue;
            }
            st.set_here(id, |h| h.keep = keep);
            let c = st.content(id).cloned();
            st.gets.retain(|g| !(g.id == id && g.kind == GetKind::Keep));
            if let Some(c) = c
                && keep
                && !self.cache.peek(c.sid, c.size).is_some_and(|b| b.is_whole())
            {
                st.add_get(id, c, GetKind::Keep);
            }
        }
        st.save_gets();
        drop(st);
        self.go_down.notify_waiters();
        self.go_down.notify_one();
        self.tell();
    }

    /// Frees the space a file takes up here. It stays in the channel.
    pub fn free_space(&self, ids: &[Id]) {
        self.set_keep(ids, false);
        let st = self.st.lock();
        for id in ids.iter().flat_map(|id| st.index.below(*id)) {
            if st.here.get(&id).is_some_and(|h| h.pending.is_some()) {
                continue;
            }
            if let Some(c) = st.index.get(id).and_then(|i| i.content.as_ref())
                && c.is_up()
                && !self.cache.in_use(c.sid)
            {
                self.cache.remove(c.sid);
            }
        }
        drop(st);
        self.st.lock().index.changes += 1;
        self.tell();
    }

    pub fn drop_get(&self, no: u64) {
        let mut st = self.st.lock();
        if let Some(at) = st.gets.iter().position(|g| g.no == no) {
            let g = st.gets.remove(at);
            if let GetKind::Copy { to } = &g.kind {
                let _ = std::fs::remove_file(unfinished(to));
            }
            st.save_gets();
        }
        drop(st);
        self.go_down.notify_waiters();
        self.tell();
    }

    pub(super) async fn run_downloads(self: Arc<Self>, lane: usize) {
        loop {
            let woken = self.go_down.notified();
            let next = {
                let mut st = self.st.lock();
                let paused = self.paused.load(Relaxed);
                // Large ones one after another, small ones side by side.
                let fits = |g: &Get| if lane == 0 { true } else { g.content.size <= 4 << 20 };
                st.gets.iter_mut().filter(|g| g.failed.is_none() && !paused && !g.active && fits(g)).min_by_key(|g| g.no).map(|g| {
                    g.active = true;
                    g.clone()
                })
            };
            let Some(g) = next else {
                woken.await;
                continue;
            };
            self.tell();
            // Ends early if it's paused or no longer wanted.
            let r = tokio::select! {
                r = self.get(&g) => Some(r),
                _ = async {
                    loop {
                        self.go_down.notified().await;
                        let st = self.st.lock();
                        if self.paused.load(Relaxed) || !st.gets.iter().any(|x| x.no == g.no) {
                            break;
                        }
                    }
                } => None,
            };
            let mut st = self.st.lock();
            st.gets.iter_mut().filter(|x| x.no == g.no).for_each(|x| x.active = false);
            match r {
                Some(Ok(())) => {
                    st.gets.retain(|x| x.no != g.no);
                    st.done_one(g.content.size);
                }
                Some(Err(ReadError::Offline)) | None => {}
                Some(Err(e)) => st.gets.iter_mut().filter(|x| x.no == g.no).for_each(|x| x.failed = Some(e.to_string())),
            }
            st.save_gets();
            st.index.changes += 1;
            drop(st);
            self.tell();
        }
    }

    async fn get(&self, g: &Get) -> Result<(), ReadError> {
        let c = &g.content;
        let disk = |e: std::io::Error| ReadError::Disk(super::up::plain(&e));
        let GetKind::Copy { to } = &g.kind else {
            let blob = self.cache.get(c.sid, c.size).map_err(disk)?;
            let blob = &blob;
            each_block((0..c.block_count()).filter(|b| !blob.has(*b)), 8, |b| async move {
                self.need(c, blob, b, &self.slow, Patience::Endless).await?;
                self.tell();
                Ok(())
            })
            .await?;
            blob.save_map();
            return Ok(());
        };
        let part = unfinished(to);
        if let Some(d) = to.parent() {
            std::fs::create_dir_all(d).map_err(disk)?;
        }
        // Not up yet, or all of it here: copied from this computer.
        let local = {
            let st = self.st.lock();
            match st.here.get(&g.id).and_then(|h| h.pending.as_ref()) {
                Some(p) => Some(self.source_path(p)),
                None => self.cache.peek(c.sid, c.size).filter(|b| b.is_whole()).map(|b| b.path().to_path_buf()),
            }
        };
        let local = match local {
            Some(l) => Some(l),
            None => match self.origin(c) {
                // Copies are kept for long, so it's looked at closely.
                Some(p) => {
                    let (from, c) = (p.clone(), c.clone());
                    let same = tokio::task::spawn_blocking(move || check(&from, &c)).await.expect("checking doesn't panic");
                    same.is_ok_and(|s| s).then_some(p)
                }
                None => None,
            },
        };
        if let Some(from) = local {
            let (p, from) = (part.clone(), from);
            tokio::task::spawn_blocking(move || std::fs::copy(from, p)).await.expect("copying doesn't panic").map_err(disk)?;
        } else {
            let fresh = !part.exists() || g.bits.is_empty();
            let f = File::options().read(true).write(true).create(true).truncate(fresh).open(&part).map_err(disk)?;
            f.set_len(c.size).map_err(disk)?;
            let bits = Mutex::new(if fresh { vec![0; c.block_count().div_ceil(8) as usize] } else { g.bits.clone() });
            let has = |b: u64| bits.lock()[b as usize / 8] >> (b % 8) & 1 == 1;
            let done = AtomicU64::new((0..c.block_count()).filter(|b| has(*b)).map(|b| c.block_len(b) as u64).sum());
            let saved = Mutex::new(Instant::now());
            let (f, bits, done, saved) = (&f, &bits, &done, &saved);
            let todo: Vec<u64> = (0..c.block_count()).filter(|b| !has(*b)).collect();
            each_block(todo.into_iter(), 8, |b| async move {
                let _p = self.slow.acquire().await.expect("never closed");
                // A piece may be in the cache already.
                let near = self.cache.peek(c.sid, c.size).filter(|x| x.has(b));
                let data = match near {
                    Some(x) => {
                        let mut buf = vec![0; c.block_len(b)];
                        x.read(b * BLOCK_PLAIN as u64, &mut buf).map_err(disk)?;
                        buf
                    }
                    None => self.fetch(c, b, Patience::Endless).await?,
                };
                f.write_all_at(&data, b * BLOCK_PLAIN as u64).map_err(disk)?;
                bits.lock()[b as usize / 8] |= 1 << (b % 8);
                let d = done.fetch_add(data.len() as u64, Relaxed) + data.len() as u64;
                let save = {
                    let mut s = saved.lock();
                    let due = s.elapsed() > Duration::from_secs(3);
                    if due {
                        *s = Instant::now();
                    }
                    due
                };
                if save {
                    // The bits may only claim what's on the disk.
                    let now = bits.lock().clone();
                    f.sync_data().map_err(disk)?;
                    let mut st = self.st.lock();
                    st.gets.iter_mut().filter(|x| x.no == g.no).for_each(|x| x.bits = now.clone());
                    st.save_gets();
                }
                self.st.lock().gets.iter_mut().filter(|x| x.no == g.no).for_each(|x| x.done = d);
                self.tell();
                Ok(())
            })
            .await?;
            f.sync_data().map_err(disk)?;
            // What's on the disk now is what went up, part by part.
            let (path, c2) = (part.clone(), c.clone());
            // What others sent has no checksum; every piece had its length.
            let good = !c.is_sealed() || tokio::task::spawn_blocking(move || check(&path, &c2)).await.expect("checking doesn't panic").map_err(disk)?;
            if !good {
                self.st.lock().gets.iter_mut().filter(|x| x.no == g.no).for_each(|x| x.bits.clear());
                return Err(ReadError::Disk("the copy came out damaged; try again".into()));
            }
        }
        if let Some(m) = self.look(|ix| ix.get(g.id).map(|i| i.modified))
            && m > 0
            && let Ok(f) = File::options().write(true).open(&part)
        {
            let _ = f.set_modified(std::time::UNIX_EPOCH + Duration::from_millis(m as u64));
        }
        std::fs::rename(&part, to).map_err(disk)
    }
}

/// Whether two paths are one on this computer.
fn same_place(a: &Path, b: &Path) -> bool {
    a == b || cfg!(windows) && a.to_string_lossy().to_uppercase() == b.to_string_lossy().to_uppercase()
}

impl State {
    fn add_get(&mut self, id: Id, content: Content, kind: GetKind) {
        let no = self.next_get;
        self.next_get += 1;
        self.gets.push(Get { no, id, content, kind, queued: now(), failed: None, bits: vec![], done: 0, active: false });
    }
}

fn unfinished(to: &Path) -> PathBuf {
    let mut n = std::ffi::OsString::from(".");
    n.push(to.file_name().unwrap_or_default());
    n.push(".teleshelf");
    to.with_file_name(n)
}

/// Compares a file with the checksums of its parts.
pub fn check(path: &Path, c: &Content) -> std::io::Result<bool> {
    use std::io::Read;
    let mut f = File::open(path)?;
    let mut buf = vec![0; 1 << 20];
    for (n, p) in c.parts.iter().enumerate() {
        let (mut left, mut h) = (c.part_len(n as u32), blake3::Hasher::new());
        while left > 0 {
            let want = left.min(buf.len() as u64) as usize;
            f.read_exact(&mut buf[..want])?;
            h.update(&buf[..want]);
            left -= want as u64;
        }
        if *h.finalize().as_bytes() != p.hash {
            return Ok(false);
        }
    }
    Ok(true)
}

/// `wide` at a time; stops at the first that fails.
pub(super) async fn each_block<F: Future<Output = Result<(), ReadError>>>(blocks: impl Iterator<Item = u64>, wide: usize, one: impl Fn(u64) -> F) -> Result<(), ReadError> {
    let mut blocks = blocks;
    let mut now: Vec<std::pin::Pin<Box<F>>> = vec![];
    loop {
        while now.len() < wide
            && let Some(b) = blocks.next()
        {
            now.push(Box::pin(one(b)));
        }
        if now.is_empty() {
            return Ok(());
        }
        std::future::poll_fn(|cx| {
            let mut any = false;
            let mut i = 0;
            while i < now.len() {
                match now[i].as_mut().poll(cx) {
                    std::task::Poll::Ready(r) => {
                        drop(now.swap_remove(i));
                        if let Err(e) = r {
                            return std::task::Poll::Ready(Err(e));
                        }
                        any = true;
                    }
                    std::task::Poll::Pending => i += 1,
                }
            }
            if any { std::task::Poll::Ready(Ok(())) } else { std::task::Poll::Pending }
        })
        .await?;
    }
}

pub(crate) async fn join_all<F: Future>(all: Vec<F>) -> Vec<F::Output> {
    let mut all: Vec<_> = all.into_iter().map(|f| (Box::pin(f), None)).collect();
    std::future::poll_fn(|cx| {
        let mut waiting = false;
        for (f, out) in all.iter_mut().filter(|a| a.1.is_none()) {
            match f.as_mut().poll(cx) {
                std::task::Poll::Ready(r) => *out = Some(r),
                std::task::Poll::Pending => waiting = true,
            }
        }
        if waiting { std::task::Poll::Pending } else { std::task::Poll::Ready(()) }
    })
    .await;
    all.into_iter().filter_map(|a| a.1).collect()
}
