//! Everything a shelf does, without a window: what's changed, what goes up,
//! what comes down.

mod backup;
mod check;
mod down;
mod list;
mod origin;
mod own;
mod spare;
mod stray;
#[cfg(test)]
mod tests;
mod up;
mod work;

pub use down::{Get, GetKind, ReadError};
pub use check::{Checked, Found, Step};
pub use list::{Fit, Restore, fits};
pub use own::Album;
pub use spare::SpareState;
pub use stray::Stray;
pub use work::Work;

pub use backup::{Backup, Pace};
use crate::cache::Cache;
use crate::crypto::{Key, RecoveryKey};
use crate::index::Index;
use crate::model::{Content, Id, Item, clean_name, now};
use crate::remote::Remote;
use crate::tg::{self, Upload};
use parking_lot::{Mutex, MutexGuard};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};
use tokio::sync::{Notify, Semaphore};

/// Where the bytes of a file that isn't up yet are.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Source {
    /// In our own cache folder.
    Cache,
    /// Where it was added from. Read there, not copied.
    File { path: PathBuf, stamp: Stamp },
}

/// To notice that a file changed while it's being read.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Stamp {
    pub size: u64,
    pub mtime: i64,
    pub nanos: i64,
}

impl Stamp {
    pub fn of(m: &std::fs::Metadata) -> Stamp {
        use std::os::unix::fs::MetadataExt;
        Stamp { size: m.len(), mtime: m.mtime(), nanos: m.mtime_nsec() }
    }
    pub fn millis(&self) -> i64 {
        self.mtime * 1000 + self.nanos / 1_000_000
    }
}

/// A part that is partly up.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Going {
    up: Upload,
    done: Vec<u8>,
    /// Posting with the same number twice posts once.
    random: i64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Pending {
    /// Its parts are those that are up already.
    content: Content,
    source: Source,
    going: Option<Going>,
    queued: i64,
    paused: bool,
    failed: Option<String>,
    /// The newest message when this began: the copy of the list mustn't claim
    /// to know everything after it.
    from: i32,
}

/// What only matters on this computer.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
struct Here {
    pending: Option<Pending>,
    /// Keep on this computer.
    keep: bool,
    /// It's being written to; if we find this at the start, we were cut off.
    work: bool,
}

struct State {
    index: Index,
    here: HashMap<Id, Here>,
    /// Messages nobody needs, deleted once the list in the channel no longer
    /// speaks of them.
    litter: Vec<i32>,
    gets: Vec<Get>,
    /// What's done of all that was asked for since there was last nothing to
    /// do: files and bytes.
    batch: (u32, u64),
    next_get: u64,
    lists: Vec<i32>,
    published: u64,
    last_change: Instant,
    first_change: Option<Instant>,
}

impl State {
    fn set_here(&mut self, id: Id, f: impl FnOnce(&mut Here)) {
        let h = self.here.entry(id).or_default();
        f(h);
        if *h == Here::default() {
            self.here.remove(&id);
            self.index.set_here::<Here>(id, None);
        } else {
            self.index.set_here(id, Some(&self.here[&id]));
        }
        self.index.changes += 1;
    }
    fn add_litter(&mut self, more: impl IntoIterator<Item = i32>) {
        let n = self.litter.len();
        self.litter.extend(more);
        if self.litter.len() != n {
            self.index.set_meta("litter", &self.litter);
        }
    }
    /// One more is done. When it was the last, counting starts afresh.
    fn done_one(&mut self, size: u64) {
        let more = self.gets.iter().any(|g| g.failed.is_none()) || self.here.values().any(|h| h.pending.as_ref().is_some_and(|p| p.failed.is_none()));
        self.batch = if more { (self.batch.0 + 1, self.batch.1 + size) } else { (0, 0) };
        self.index.set_meta("batch", &self.batch);
    }
    /// From before this was counted: the files that went up in one go with
    /// those that still wait.
    fn guess_batch(&self) -> (u32, u64) {
        let Some(mut at) = self.here.values().filter_map(|h| h.pending.as_ref()).map(|p| p.queued).max() else { return (0, 0) };
        let mut up: Vec<(i64, u64)> = self.index.all().filter(|i| i.is_up()).filter_map(|i| Some((i.added, i.content.as_ref()?.size))).collect();
        up.sort_unstable_by_key(|f| std::cmp::Reverse(f.0));
        let mut sum = (0, 0);
        for (added, size) in up {
            if at - added > 600_000 {
                break;
            }
            at = at.min(added);
            sum = (sum.0 + 1, sum.1 + size);
        }
        sum
    }
    fn save_gets(&self) {
        self.index.set_meta("gets", &self.gets);
    }
    /// What a file holds now, whether it's up or not.
    fn content(&self, id: Id) -> Option<&Content> {
        match self.here.get(&id).and_then(|h| h.pending.as_ref()) {
            Some(p) => Some(&p.content),
            None => self.index.get(id)?.content.as_ref(),
        }
    }
}

/// A steady look at how fast it goes.
#[derive(Default)]
pub struct Meter(Mutex<VecDeque<(Instant, u64)>>);

impl Meter {
    const OVER: Duration = Duration::from_secs(30);
    pub fn add(&self, n: usize) {
        let mut q = self.0.lock();
        q.push_back((Instant::now(), n as u64));
        while q.front().is_some_and(|f| f.0.elapsed() > Meter::OVER) {
            q.pop_front();
        }
    }
    /// Bytes a second.
    pub fn speed(&self) -> u64 {
        let q = self.0.lock();
        let recent = q.iter().filter(|x| x.0.elapsed() <= Meter::OVER);
        let first = recent.clone().next().map_or(Duration::ZERO, |f| f.0.elapsed());
        (recent.map(|x| x.1).sum::<u64>() as f64 / first.max(Duration::from_secs(2)).as_secs_f64()) as u64
    }
}

/// Spreads bytes over time.
#[derive(Default)]
struct Throttle {
    limit: AtomicU64,
    free_at: Mutex<Option<Instant>>,
}

impl Throttle {
    async fn take(&self, n: usize) {
        let limit = self.limit.load(Relaxed);
        if limit == 0 {
            return;
        }
        let at = {
            let mut f = self.free_at.lock();
            let start = f.unwrap_or_else(Instant::now).max(Instant::now());
            *f = Some(start + Duration::from_secs_f64(n as f64 / limit as f64));
            start
        };
        tokio::time::sleep_until(at.into()).await;
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Limits {
    pub cache: u64,
    /// Bytes a second, 0 for none.
    pub up: u64,
    pub down: u64,
    pub trash_days: u32,
    /// Make small versions of large videos.
    pub small: bool,
}

impl Default for Limits {
    fn default() -> Limits {
        Limits { cache: 50_000_000_000, up: 0, down: 0, trash_days: 30, small: true }
    }
}

pub struct Engine {
    backups: backup::Backups,
    pub remote: Remote,
    pub channel: i64,
    list_key: Key,
    label_key: Key,
    dir: PathBuf,
    device: [u8; 8],
    part_blocks: u32,
    st: Mutex<State>,
    cache: Cache,
    works: Mutex<HashMap<Id, Arc<Work>>>,
    limits: Mutex<Limits>,
    rt: tokio::runtime::Handle,
    me: Weak<Engine>,

    ups: Mutex<HashMap<Id, tokio::task::AbortHandle>>,
    up_lane: Arc<Semaphore>,
    /// For what someone is waiting for, and for what can wait.
    fast: Semaphore,
    slow: Semaphore,
    asking: Mutex<HashMap<(Id, u64), Arc<tokio::sync::Mutex<()>>>>,
    /// What has its original on this computer, as far as we know.
    near: Mutex<std::collections::HashSet<Id>>,
    looking_near: AtomicBool,
    /// Goes up when an original turned up or went away.
    pub near_turn: AtomicU64,
    /// Those that a preview can't be made of.
    no_thumb: Mutex<std::collections::HashSet<Id>>,
    /// The same of those Telegram has no preview of.
    no_theirs: Mutex<std::collections::HashSet<Id>>,
    /// So many previews are made at once for files that are up already.
    drawing: Semaphore,
    up_rate: Throttle,
    down_rate: Throttle,
    pub up: Meter,
    pub down: Meter,

    go_up: Notify,
    go_down: Notify,
    go_list: Notify,
    go_small: Notify,
    go_spare: Notify,
    go_stray: Notify,
    go_seal: Notify,
    strays: Mutex<Vec<Stray>>,
    /// Someone's waiting for files to show up in the channel, until then.
    expecting: Mutex<Option<Instant>>,
    /// The whole channel is to be looked through again.
    all_strays: AtomicBool,
    spare_problem: Mutex<Option<String>>,
    pub paused: AtomicBool,
    ready: tokio::sync::watch::Sender<bool>,
    /// The channel can be used, though the list may not be here yet.
    joined: tokio::sync::watch::Sender<bool>,
    restore: Mutex<Option<Restore>>,
    note: Mutex<Option<Note>>,
    hook: Mutex<Option<Box<dyn Fn() + Send>>>,
    /// Someone who wants to know which entry changed (the mounted folder).
    pub on_entry: Mutex<Option<Box<dyn Fn(Id, &str) + Send>>>,
    tasks: Mutex<Vec<tokio::task::AbortHandle>>,
}

/// How far something is.
#[derive(Clone, Debug, PartialEq)]
pub struct Transfer {
    pub id: Id,
    pub name: String,
    pub done: u64,
    pub size: u64,
    pub state: Going2,
    pub part: u32,
    pub parts: u32,
    pub kind: Way,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Way {
    Up,
    /// Saving a copy; the number is for [`Engine::drop_get`].
    Copy(u64),
    Keep,
    /// Coming here to be sent again, encrypted.
    Seal,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Going2 {
    Now,
    Waiting,
    Paused,
    Failed(String),
}

/// What the little marks beside a file say.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Marks {
    /// The second tick.
    pub up: bool,
    /// All of it is on this computer: it opens without a download.
    pub here: bool,
    /// Because the original is still where it was added from.
    pub original: bool,
    pub keep: bool,
    pub failed: bool,
    pub paused: bool,
    /// In the channel as somebody else sent it, not encrypted.
    pub open: bool,
}

/// Something to tell the person.
#[derive(Clone, Debug)]
pub struct Note {
    pub text: String,
    /// A folder on the shelf that was copied from there just now, once.
    pub copied: Option<(Id, PathBuf)>,
}

impl Engine {
    pub fn open(dir: &Path, key: &RecoveryKey, remote: Remote, channel: i64, limits: Limits, part_blocks: u32) -> anyhow::Result<Arc<Engine>> {
        std::fs::create_dir_all(dir)?;
        for d in ["thumbs", "work"] {
            std::fs::create_dir_all(dir.join(d))?;
        }
        let index = Index::open(&dir.join("shelf.db"))?;
        let device = index.meta("device").unwrap_or_else(|| {
            let d: [u8; 8] = crate::crypto::random();
            index.set_meta("device", &d);
            d
        });
        let here: HashMap<Id, Here> = index.here().into_iter().collect();
        let mut st = State {
            here,
            litter: index.meta("litter").unwrap_or_default(),
            gets: index.meta("gets").unwrap_or_default(),
            batch: (0, 0),
            next_get: 1,
            lists: index.meta("lists").unwrap_or_default(),
            published: 0,
            last_change: Instant::now(),
            first_change: None,
            index,
        };
        st.batch = st.index.meta("batch").unwrap_or_else(|| st.guess_batch());
        st.next_get = st.gets.iter().map(|g| g.no).max().unwrap_or(0) + 1;
        st.index.shared_changes = st.index.meta::<bool>("unpublished").unwrap_or(false) as u64;
        let backups = backup::Backups::open(dir)?;
        let e = Arc::new_cyclic(|me| Engine {
            backups,
            remote,
            channel,
            list_key: key.list_key(),
            label_key: key.label_key(),
            device,
            part_blocks,
            st: Mutex::new(st),
            cache: Cache::new(dir.join("cache")).expect("the cache folder"),
            works: Default::default(),
            limits: Default::default(),
            rt: tokio::runtime::Handle::current(),
            me: me.clone(),
            ups: Default::default(),
            up_lane: Arc::new(Semaphore::new(16)),
            fast: Semaphore::new(12),
            slow: Semaphore::new(10),
            asking: Default::default(),
            near: Default::default(),
            looking_near: Default::default(),
            near_turn: Default::default(),
            no_thumb: Default::default(),
            no_theirs: Default::default(),
            drawing: Semaphore::new(2),
            up_rate: Default::default(),
            down_rate: Default::default(),
            up: Default::default(),
            down: Default::default(),
            go_up: Notify::new(),
            go_down: Notify::new(),
            go_list: Notify::new(),
            go_small: Notify::new(),
            go_spare: Notify::new(),
            go_stray: Notify::new(),
            go_seal: Notify::new(),
            strays: Default::default(),
            expecting: Default::default(),
            all_strays: Default::default(),
            spare_problem: Default::default(),
            paused: AtomicBool::new(false),
            ready: tokio::sync::watch::channel(false).0,
            joined: tokio::sync::watch::channel(false).0,
            restore: Default::default(),
            note: Default::default(),
            hook: Default::default(),
            on_entry: Default::default(),
            tasks: Default::default(),
            dir: dir.into(),
        });
        e.set_limits(limits);
        e.recover_works();
        Ok(e)
    }

    fn arc(&self) -> Arc<Engine> {
        self.me.upgrade().expect("still here")
    }

    /// Begins working: connects, takes in what other computers changed, then
    /// moves files.
    pub fn start(&self) {
        let e = self.arc();
        let mut tasks = vec![];
        {
            let e = e.clone();
            tasks.push(self.rt.spawn(async move { e.run_lists().await }).abort_handle());
        }
        {
            let e = e.clone();
            tasks.push(self.rt.spawn(async move { e.run_backups().await }).abort_handle());
        }
        {
            let e = e.clone();
            tasks.push(self.rt.spawn(async move { e.run_small().await }).abort_handle());
        }
        {
            let e = e.clone();
            tasks.push(
                self.rt
                    .spawn(async move {
                        let mut ready = e.ready.subscribe();
                        if ready.wait_for(|r| *r).await.is_ok() {
                            let e = e.clone();
                            let _ = tokio::task::spawn_blocking(move || e.find_origins()).await;
                        }
                    })
                    .abort_handle(),
            );
        }
        {
            let e = e.clone();
            tasks.push(self.rt.spawn(async move { e.run_spare().await }).abort_handle());
        }
        {
            let e = e.clone();
            tasks.push(self.rt.spawn(async move { e.run_strays().await }).abort_handle());
        }
        {
            let e = e.clone();
            tasks.push(self.rt.spawn(async move { e.run_seal().await }).abort_handle());
        }
        for lane in 0..up::LANES {
            let e = e.clone();
            tasks.push(self.rt.spawn(async move { e.run_uploads(lane).await }).abort_handle());
        }
        for lane in 0..6 {
            let e = e.clone();
            tasks.push(self.rt.spawn(async move { e.run_downloads(lane).await }).abort_handle());
        }
        {
            let e = e.clone();
            tasks.push(
                self.rt
                    .spawn(async move {
                        loop {
                            tokio::time::sleep(Duration::from_secs(20)).await;
                            let e2 = e.clone();
                            let _ = tokio::task::spawn_blocking(move || e2.housekeeping()).await;
                        }
                    })
                    .abort_handle(),
            );
        }
        {
            let mut s = self.remote.status();
            tasks.push(
                self.rt
                    .spawn(async move {
                        while s.changed().await.is_ok() {
                            e.tell();
                        }
                    })
                    .abort_handle(),
            );
        }
        self.tasks.lock().extend(tasks);
    }

    /// Stops moving files and saves how far things are. If there's something
    /// new in the list, it goes to the channel first, for at most `wait`.
    pub async fn stop(&self, wait: Duration) {
        let left: Vec<_> = self.tasks.lock().drain(..).collect();
        left.iter().for_each(|t| t.abort());
        self.ups.lock().drain().for_each(|(_, t)| t.abort());
        self.commit_works();
        if *self.ready.borrow() && self.unpublished() {
            let _ = tokio::time::timeout(wait, self.publish()).await;
        }
        self.cache.save_maps();
        self.remote.close();
    }

    pub fn set_hook(&self, f: impl Fn() + Send + 'static) {
        *self.hook.lock() = Some(Box::new(f));
    }
    /// Something changed that can be seen.
    fn tell(&self) {
        if let Some(h) = self.hook.lock().as_ref() {
            h();
        }
    }

    /// The state, for a change that others should hear about.
    fn change(&self) -> Change<'_> {
        let st = self.st.lock();
        Change { before: st.index.shared_changes, st, e: self }
    }

    pub fn set_limits(&self, l: Limits) {
        self.up_rate.limit.store(l.up, Relaxed);
        self.down_rate.limit.store(l.down, Relaxed);
        *self.limits.lock() = l;
    }

    pub fn note(&self) -> Option<Note> {
        self.note.lock().take()
    }
    fn say(&self, s: impl Into<String>) {
        *self.note.lock() = Some(Note { text: s.into(), copied: None });
        self.tell();
    }

    // ---- looking ----

    pub fn look<R>(&self, f: impl FnOnce(&Index) -> R) -> R {
        f(&self.st.lock().index)
    }
    /// A steady look at everything, including what isn't up yet.
    pub fn peek<R>(&self, f: impl FnOnce(&Peek) -> R) -> R {
        f(&Peek(&self.st.lock()))
    }
    pub fn changes(&self) -> u64 {
        self.st.lock().index.changes
    }
    /// Several files at once, as asking is cheap but locking isn't.
    pub fn marks(&self, ids: &[Id]) -> Vec<Marks> {
        let st = self.st.lock();
        let near = self.near.lock();
        ids.iter()
            .map(|id| {
                let h = st.here.get(id);
                let p = h.and_then(|h| h.pending.as_ref());
                let c = st.content(*id);
                let original = c.is_some_and(|c| near.contains(&c.sid));
                Marks {
                    up: p.is_none() && st.index.get(*id).is_some_and(Item::is_up),
                    original,
                    here: p.is_some() || original || c.is_some_and(|c| self.cache.peek(c.sid, c.size).is_some_and(|b| b.is_whole())),
                    keep: h.is_some_and(|h| h.keep),
                    failed: p.is_some_and(|p| p.failed.is_some()),
                    paused: p.is_some_and(|p| p.paused),
                    open: st.index.get(*id).is_some_and(Item::is_open),
                }
            })
            .collect()
    }
    pub fn size(&self, id: Id) -> u64 {
        if let Some(w) = self.works.lock().get(&id) {
            return w.size();
        }
        self.st.lock().content(id).map_or(0, |c| c.size)
    }
    pub fn content(&self, id: Id) -> Option<Content> {
        self.st.lock().content(id).cloned()
    }

    /// Files and bytes that are done of what's under way.
    pub fn batch(&self) -> (u32, u64) {
        self.st.lock().batch
    }
    pub fn transfers(&self) -> Vec<Transfer> {
        let mut st = self.st.lock();
        let ups = self.ups.lock();
        let paused = self.paused.load(Relaxed);
        let mut out: Vec<(i64, Transfer)> = vec![];
        for (id, h) in &st.here {
            let (Some(p), Some(i)) = (&h.pending, st.index.get(*id)) else { continue };
            let c = &p.content;
            let whole: u64 = (0..c.parts.len() as u32).map(|n| c.part_len(n)).sum();
            let going = p.going.as_ref().map_or(0, |g| (g.done.iter().map(|b| b.count_ones() as u64).sum::<u64>() * crate::crypto::BLOCK_PLAIN as u64).min(c.part_len(c.parts.len() as u32)));
            let state = match &p.failed {
                Some(f) => Going2::Failed(f.clone()),
                None if p.paused || paused => Going2::Paused,
                None if ups.contains_key(id) => Going2::Now,
                None => Going2::Waiting,
            };
            out.push((p.queued, Transfer { id: *id, name: Engine::small_name_of(&st.index, i).unwrap_or_else(|| i.name.clone()), done: whole + going, size: c.size, state, part: (c.parts.len() as u32 + 1).min(c.part_count()), parts: c.part_count(), kind: Way::Up }));
        }
        for g in &st.gets {
            let state = match &g.failed {
                Some(f) => Going2::Failed(f.clone()),
                None if paused => Going2::Paused,
                None if g.active => Going2::Now,
                None => Going2::Waiting,
            };
            let (done, kind) = match g.kind {
                GetKind::Copy { .. } => (g.done, Way::Copy(g.no)),
                GetKind::Keep => (self.cache.peek(g.content.sid, g.content.size).map_or(0, |b| b.held()), Way::Keep),
            };
            let name = match &g.kind {
                GetKind::Copy { to } => to.file_name().map_or(String::new(), |n| n.to_string_lossy().into()),
                GetKind::Keep => st.index.get(g.id).map_or(String::new(), |i| i.name.clone()),
            };
            out.push((g.queued, Transfer { id: g.id, name, done, size: g.content.size, state, part: 1, parts: 1, kind }));
        }
        for (n, id) in self.sealing(&st.index).into_iter().enumerate() {
            let Some((i, c)) = st.index.get(id).and_then(|i| Some((i, i.content.as_ref()?))) else { continue };
            // From now on it's on its way up.
            if st.here.get(&id).is_some_and(|h| h.pending.is_some()) {
                continue;
            }
            let state = if paused { Going2::Paused } else if n == 0 { Going2::Now } else { Going2::Waiting };
            out.push((i64::MAX, Transfer { id, name: i.name.clone(), done: self.cache.peek(c.sid, c.size).map_or(0, |b| b.held()), size: c.size, state, part: 1, parts: 1, kind: Way::Seal }));
        }
        // The rest was deleted before it was done.
        if out.is_empty() && st.batch != (0, 0) {
            st.batch = (0, 0);
            st.index.set_meta("batch", &st.batch);
        }
        // What's moving first, then in the order it was asked for.
        out.sort_by_key(|(q, t)| (!matches!(t.state, Going2::Now), matches!(t.state, Going2::Failed(_)), *q));
        out.into_iter().map(|t| t.1).collect()
    }

    /// Bytes on this computer's disk.
    pub fn cache_size(&self) -> u64 {
        self.cache.all().iter().map(|k| k.1).sum()
    }

    // ---- changing ----

    pub fn new_folder(&self, parent: Id, name: &str) -> Option<Id> {
        let name = clean_name(name.trim())?;
        let mut c = self.change();
        if !c.st.index.is_dir(parent) {
            return None;
        }
        let i = c.st.index.new_item(parent, &name, None);
        Some(c.st.index.put(i, true))
    }

    pub fn rename(&self, id: Id, name: &str) -> bool {
        let Some(name) = clean_name(name.trim()) else { return false };
        let mut c = self.change();
        c.st.index.edit(id, true, |i| i.name = name).is_some()
    }

    /// Moves into a folder; never into itself.
    pub fn move_to(&self, ids: &[Id], folder: Id) {
        let mut c = self.change();
        if !c.st.index.is_dir(folder) {
            return;
        }
        for &id in ids {
            if id != folder && !(folder != Id::ROOT && c.st.index.is_within(folder, id)) && c.st.index.get(id).is_some_and(|i| i.parent != folder) {
                c.st.index.edit(id, true, |i| i.parent = folder);
            }
        }
    }

    /// From the mounted folder: both at once, exactly this name.
    pub fn move_as(&self, id: Id, folder: Id, name: &str) -> bool {
        let mut c = self.change();
        if folder != Id::ROOT && c.st.index.is_within(folder, id) {
            return false;
        }
        c.st.index
            .edit(id, true, |i| {
                i.parent = folder;
                i.name = name.into()
            })
            .is_some()
    }

    pub fn trash(&self, ids: &[Id]) {
        let t = now();
        {
            let mut c = self.change();
            for &id in ids {
                if c.st.index.get(id).is_some_and(|i| i.trashed == 0) {
                    c.st.index.edit(id, true, |i| i.trashed = t);
                }
            }
        }
        self.stop_unwanted();
    }

    /// Deleted in the mounted folder. What was there only for a moment, as
    /// programs do while saving, isn't worth keeping.
    pub fn remove_file(&self, id: Id) {
        let brief = self.look(|ix| ix.get(id).is_some_and(|i| !i.is_up() && now() - i.added < 120_000));
        if brief { self.purge(&[id]) } else { self.trash(&[id]) }
    }

    /// An empty folder is deleted, as the last step of deleting all in it.
    /// What was in it goes with it, so that it's one thing in the trash.
    pub fn remove_folder(&self, id: Id) {
        let lately = now() - 600_000;
        let inside: Vec<Id> = self.look(|ix| ix.trash().filter(|i| i.parent == id && i.trashed > lately).map(|i| i.id).collect());
        if inside.is_empty() {
            return self.purge(&[id]);
        }
        let mut c = self.change();
        for i in inside {
            c.st.index.edit(i, true, |i| i.trashed = 0);
        }
        c.st.index.edit(id, true, |i| i.trashed = now());
    }

    /// Bytes of all files, and what's free on this computer's disk.
    pub fn used(&self) -> u64 {
        self.look(|ix| ix.all().map(Item::size).sum())
    }
    pub fn disk_free(&self) -> u64 {
        free_at(&self.dir).unwrap_or(0)
    }

    pub fn restore_items(&self, ids: &[Id]) {
        {
            let mut c = self.change();
            for &id in ids {
                let Some(i) = c.st.index.get(id) else { continue };
                let home = if c.st.index.is_dir(i.parent) && !c.st.index.in_trash(i.parent) { i.parent } else { Id::ROOT };
                c.st.index.edit(id, true, |i| {
                    i.trashed = 0;
                    i.parent = home;
                });
            }
        }
        self.go_up.notify_waiters();
    }

    /// Gone for good, with everything in it.
    pub fn purge(&self, ids: &[Id]) {
        {
            let mut c = self.change();
            let all: Vec<Id> = ids.iter().flat_map(|id| c.st.index.below(*id)).filter(|id| *id != Id::ROOT).collect();
            let st = &mut *c.st;
            let mut litter = vec![];
            st.index.together(|ix| {
                for &id in &all {
                    if let Some(p) = st.here.remove(&id).and_then(|h| h.pending) {
                        litter.extend(p.content.parts.iter().map(|p| p.msg));
                        self.forget_content(&p.content);
                    }
                    ix.set_here::<Here>(id, None);
                    let was_shared = ix.get(id).is_some_and(Item::is_up);
                    if was_shared {
                        ix.edit(id, true, |i| {
                            i.dead = true;
                            i.trashed = 0;
                            if let Some(c) = i.content.take() {
                                litter.extend(c.parts.iter().map(|p| p.msg));
                                self.forget_content(&c);
                            }
                        });
                    } else {
                        ix.forget(id);
                    }
                }
            });
            st.gets.retain(|g| !all.contains(&g.id));
            st.save_gets();
            st.add_litter(litter);
        }
        self.stop_unwanted();
    }

    fn forget_content(&self, c: &Content) {
        self.cache.remove(c.sid);
        let _ = std::fs::remove_file(self.thumb_path(c.sid));
    }

    pub fn empty_trash(&self) {
        let ids: Vec<Id> = self.look(|ix| ix.trash().map(|i| i.id).collect());
        self.purge(&ids);
    }

    pub fn set_pinned(&self, id: Id, on: bool) {
        self.change().st.index.edit(id, true, |i| i.pinned = on);
    }
    pub fn set_look(&self, id: Id, look: Option<(u8, u8)>) {
        self.change().st.index.edit(id, true, |i| i.look = look);
    }
    /// Keeps in mind where someone stopped in something of this length, in
    /// seconds. Not at its very beginning or end.
    pub fn stopped_at(&self, id: Id, at: f64, length: f64) {
        let end = (length * 0.03).clamp(5.0, 30.0);
        let spot = (at >= 10.0 && at < length - end).then_some((at, length));
        self.st.lock().index.set_spot(id, spot);
    }
    pub fn set_modified(&self, id: Id, at: i64) {
        self.change().st.index.edit(id, true, |i| i.modified = at);
    }

    /// Ends uploads of files that were deleted or replaced.
    fn stop_unwanted(&self) {
        let st = self.st.lock();
        self.ups.lock().retain(|id, t| {
            let wanted = st.here.get(id).is_some_and(|h| h.pending.is_some()) && !st.index.in_trash(*id);
            if !wanted {
                t.abort();
            }
            wanted
        });
        drop(st);
        self.go_up.notify_waiters();
        self.go_down.notify_waiters();
    }

    pub fn pause(&self, on: bool) {
        self.paused.store(on, Relaxed);
        if on {
            self.ups.lock().drain().for_each(|(_, t)| t.abort());
        }
        self.go_up.notify_waiters();
        self.go_down.notify_waiters();
        self.tell();
    }

    pub fn pause_one(&self, id: Id, on: bool) {
        self.st.lock().set_here(id, |h| {
            if let Some(p) = &mut h.pending {
                p.paused = on;
            }
        });
        if on && let Some(t) = self.ups.lock().remove(&id) {
            t.abort();
        }
        self.go_up.notify_waiters();
        self.tell();
    }

    pub fn retry(&self, id: Id) {
        let mut st = self.st.lock();
        if st.here.get(&id).is_some_and(|h| h.pending.is_some()) {
            st.set_here(id, |h| h.pending.iter_mut().for_each(|p| p.failed = None));
        }
        st.gets.iter_mut().filter(|g| g.id == id).for_each(|g| g.failed = None);
        st.save_gets();
        drop(st);
        self.go_up.notify_waiters();
        self.go_down.notify_waiters();
        self.tell();
    }

    // ---- keeping house ----

    pub fn thumb_path(&self, sid: Id) -> PathBuf {
        self.dir.join("thumbs").join(format!("{}.jpg", sid.hex()))
    }

    fn housekeeping(&self) {
        let limits = self.limits.lock().clone();
        if limits.trash_days > 0 {
            let old = now() - limits.trash_days as i64 * 86_400_000;
            let gone: Vec<Id> = self.look(|ix| ix.trash().filter(|i| i.trashed < old).map(|i| i.id).collect());
            if !gone.is_empty() {
                self.purge(&gone);
            }
        }
        self.clear_own();
        self.trim_cache(limits.cache);
    }

    /// Makes room, starting with what wasn't used for longest.
    pub fn trim_cache(&self, limit: u64) {
        let mut all = self.cache.all();
        let (mut known, mut stay) = (HashMap::new(), std::collections::HashSet::new());
        {
            let st = self.st.lock();
            for i in st.index.every() {
                if let Some(c) = &i.content {
                    known.insert(c.sid, c.size);
                }
            }
            for (id, h) in &st.here {
                if let Some(p) = &h.pending {
                    stay.insert(p.content.sid);
                }
                if h.keep && let Some(c) = st.content(*id) {
                    stay.insert(c.sid);
                }
            }
        }
        let mut total: u64 = all.iter().map(|a| a.1).sum();
        all.sort_by_key(|(k, _)| (known.contains_key(&k.sid), k.used));
        for (k, bytes) in &all {
            let wanted = known.contains_key(&k.sid);
            if stay.contains(&k.sid) || (wanted && total <= limit) || self.cache.in_use(k.sid) {
                continue;
            }
            self.cache.remove(k.sid);
            total -= bytes;
        }
        // Only what's open is left; let go of what's behind and far ahead.
        if total > limit {
            for (k, _) in &all {
                if total <= limit {
                    break;
                }
                if !stay.contains(&k.sid)
                    && let Some(size) = known.get(&k.sid)
                    && let Some(b) = self.cache.peek(k.sid, *size)
                {
                    total = total.saturating_sub(b.shrink(total - limit));
                }
            }
        }
    }
}

pub struct Peek<'a>(&'a State);

impl Peek<'_> {
    pub fn index(&self) -> &Index {
        &self.0.index
    }
    /// What a file holds now.
    pub fn content(&self, id: Id) -> Option<&Content> {
        self.0.content(id)
    }
    /// Files that aren't up, and whether something is wrong with them.
    pub fn waiting(&self) -> impl Iterator<Item = (Id, bool)> {
        self.0.here.iter().filter_map(|(id, h)| h.pending.as_ref().map(|p| (*id, p.failed.is_some())))
    }
    pub fn keep(&self, id: Id) -> bool {
        self.0.here.get(&id).is_some_and(|h| h.keep)
    }
}

/// Holds the state while something is changed; afterwards the list is sent to
/// the channel by and by, and the window is told.
struct Change<'a> {
    st: MutexGuard<'a, State>,
    e: &'a Engine,
    before: u64,
}

impl Drop for Change<'_> {
    fn drop(&mut self) {
        let st = &mut *self.st;
        if st.index.shared_changes != self.before {
            st.last_change = Instant::now();
            if st.first_change.is_none() {
                st.first_change = Some(Instant::now());
                st.index.set_meta("unpublished", &true);
            }
            self.e.go_list.notify_one();
        }
        self.e.tell();
    }
}

fn explain(e: &tg::Error) -> String {
    e.to_string()
}

impl Engine {
    /// Bytes of these files that are on this computer.
    pub fn held(&self, ids: &[Id]) -> u64 {
        let list: Vec<(Id, u64, bool)> = {
            let st = self.st.lock();
            let near = self.near.lock();
            ids.iter().filter_map(|id| st.content(*id).map(|c| (c.sid, c.size, near.contains(&c.sid) || st.here.get(id).is_some_and(|h| h.pending.is_some())))).collect()
        };
        list.into_iter().map(|(sid, size, all)| if all { size } else { self.cache.peek(sid, size).map_or(0, |b| b.held()) }).sum()
    }
}

/// Room left on the disk a path is on, or will be on.
pub fn free_at(p: &Path) -> Option<u64> {
    use std::os::unix::ffi::OsStrExt;
    let p = p.ancestors().find(|p| p.exists())?;
    let p = std::ffi::CString::new(p.as_os_str().as_bytes()).ok()?;
    // SAFETY: a plain struct of numbers, filled by the call.
    let mut v: libc::statvfs = unsafe { std::mem::zeroed() };
    (unsafe { libc::statvfs(p.as_ptr(), &mut v) } == 0).then_some(v.f_bavail as u64 * v.f_frsize as u64)
}

/// How far a shelf is, read from outside while the app runs. Changes nothing.
/// The files still waiting, with why if they failed, and those that are up.
#[cfg(debug_assertions)]
#[doc(hidden)]
#[allow(clippy::type_complexity)]
pub fn peek(db: &Path) -> anyhow::Result<(Vec<(Id, u64, Option<String>, Source)>, Vec<crate::model::Item>)> {
    use rusqlite::{Connection, OpenFlags};
    let db = Connection::open_with_flags(db, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    db.busy_timeout(Duration::from_secs(5))?;
    let mut waiting = vec![];
    for r in db.prepare("SELECT id, data FROM here")?.query_map([], |r| Ok((r.get::<_, [u8; 16]>(0)?, r.get::<_, Vec<u8>>(1)?)))? {
        let (id, d) = r?;
        if let Some(p) = postcard::from_bytes::<Here>(&d)?.pending {
            waiting.push((Id(id), p.content.size, p.failed, p.source));
        }
    }
    let mut items = vec![];
    for r in db.prepare("SELECT data FROM items")?.query_map([], |r| r.get::<_, Vec<u8>>(0))? {
        items.push(postcard::from_bytes(&r?)?);
    }
    Ok((waiting, items))
}
