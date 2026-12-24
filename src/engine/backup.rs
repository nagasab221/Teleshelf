//! Folders of this computer that are kept on the shelf: what's new or changed
//! in them goes up by itself. Nothing is ever taken off the shelf because it's
//! gone here, and nothing here is ever touched.

use super::*;
use rusqlite::{Connection, params};
use std::ffi::OsStr;
use std::os::unix::ffi::{OsStrExt, OsStringExt};

/// How often the folders are gone through, at most.
const EVERY: Duration = Duration::from_secs(60);
/// A file written to just now is probably not finished.
const SETTLED: i64 = 5_000;

/// How a folder is doing.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Backup {
    pub path: PathBuf,
    pub folder: Id,
    pub files: u64,
    /// Left out, as they couldn't be read.
    pub bad: u32,
    /// Why it isn't going on.
    pub problem: Option<String>,
    /// Gone through at least once since the start.
    pub looked: bool,
}

pub(super) struct Backups {
    db: Mutex<Connection>,
    all: Mutex<Vec<Backup>>,
    go: Notify,
    /// One round at a time.
    turn: Mutex<()>,
}

/// What a file was when it was last taken in, and what it is on the shelf.
type Known = (Stamp, Id);

#[derive(Default)]
struct Round {
    files: u64,
    new: u32,
    changed: u32,
    /// New here, but on the shelf already.
    there: u32,
    bad: u32,
    /// Not finished: another look soon.
    unsettled: bool,
}

impl Backups {
    pub fn open(dir: &Path) -> anyhow::Result<Backups> {
        let db = Connection::open(dir.join("backups.db"))?;
        db.execute_batch(
            "PRAGMA journal_mode=WAL; PRAGMA synchronous=NORMAL;
             CREATE TABLE IF NOT EXISTS roots(path BLOB PRIMARY KEY, folder BLOB NOT NULL);
             CREATE TABLE IF NOT EXISTS files(root BLOB, rel BLOB, size INTEGER, mtime INTEGER, nanos INTEGER, id BLOB, PRIMARY KEY(root, rel)) WITHOUT ROWID;
             CREATE INDEX IF NOT EXISTS by_id ON files(id);",
        )?;
        let all = db
            .prepare("SELECT path, folder, (SELECT count(*) FROM files WHERE root=path) FROM roots ORDER BY rowid")?
            .query_map([], |r| Ok(Backup { path: PathBuf::from(std::ffi::OsString::from_vec(r.get(0)?)), folder: Id(r.get(1)?), files: r.get::<_, i64>(2)? as u64, ..Default::default() }))?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(Backups { db: Mutex::new(db), all: Mutex::new(all), go: Notify::new(), turn: Default::default() })
    }

    fn known(&self, root: &Path) -> rusqlite::Result<HashMap<PathBuf, Known>> {
        let db = self.db.lock();
        let mut q = db.prepare_cached("SELECT rel, size, mtime, nanos, id FROM files WHERE root=?")?;
        let r = q.query_map([root.as_os_str().as_bytes()], |r| {
            Ok((PathBuf::from(std::ffi::OsString::from_vec(r.get(0)?)), (Stamp { size: r.get::<_, i64>(1)? as u64, mtime: r.get(2)?, nanos: r.get(3)? }, Id(r.get(4)?))))
        })?;
        r.collect()
    }

    fn note(&self, root: &Path, seen: &[(PathBuf, Known)]) -> rusqlite::Result<()> {
        let mut db = self.db.lock();
        let t = db.transaction()?;
        for (rel, (s, id)) in seen {
            t.prepare_cached("INSERT OR REPLACE INTO files VALUES(?,?,?,?,?,?)")?.execute(params![root.as_os_str().as_bytes(), rel.as_os_str().as_bytes(), s.size as i64, s.mtime, s.nanos, id.0])?;
        }
        t.commit()
    }

    /// The file changed while it went up, and was taken as it is now.
    pub fn restamp(&self, id: Id, s: Stamp) {
        let _ = self.db.lock().execute("UPDATE files SET size=?, mtime=?, nanos=? WHERE id=?", params![s.size as i64, s.mtime, s.nanos, id.0]);
    }

    fn set(&self, path: &Path, f: impl FnOnce(&mut Backup)) {
        if let Some(b) = self.all.lock().iter_mut().find(|b| b.path == path) {
            f(b);
        }
    }
}

/// Where our own folder is shown. What's in there is on the shelf already.
pub(super) fn shown() -> Vec<PathBuf> {
    let s = std::fs::read_to_string("/proc/self/mounts").unwrap_or_default();
    s.lines().filter(|l| l.contains(" fuse.teleshelf ")).filter_map(|l| l.split(' ').nth(1)).map(|p| PathBuf::from(p.replace("\\040", " ").replace("\\011", "\t").replace("\\012", "\n").replace("\\134", "\\"))).collect()
}

/// Downloads that aren't finished, and the like.
fn passing(name: &OsStr) -> bool {
    let n = name.to_string_lossy().to_lowercase();
    [".part", ".crdownload", ".tmp", ".swp"].iter().any(|e| n.ends_with(e)) || n.starts_with("~$") || n.starts_with(".~lock.") || n.starts_with(".trash-")
}

impl Engine {
    pub fn backups(&self) -> Vec<Backup> {
        self.backups.all.lock().clone()
    }

    /// Whether what changes in a folder goes up by itself.
    pub fn is_synced(&self, path: &Path) -> bool {
        self.backups.all.lock().iter().any(|b| path.starts_with(&b.path))
    }

    /// Keeps a folder synced from now on: with one on the shelf that holds a
    /// copy of it, or else with one of its name at the top. The error is for
    /// the person.
    pub fn add_backup(&self, path: &Path, with: Option<Id>) -> Result<(), String> {
        let path = std::fs::canonicalize(path).map_err(|e| format!("{}: {}", path.display(), up::plain(&e)))?;
        if !path.is_dir() {
            return Err(format!("{} isn't a folder.", path.display()));
        }
        let home = std::env::var_os("HOME").map(PathBuf::from);
        if path.parent().is_none() || home.as_deref().is_some_and(|h| h.starts_with(&path)) {
            return Err("That's too much to keep synced: it has the caches and settings of every program in it. Choose the folders that matter, one by one.".into());
        }
        if path.starts_with(&self.dir) || shown().iter().any(|m| path.starts_with(m)) {
            return Err("That folder is on the shelf already.".into());
        }
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        {
            let mut all = self.backups.all.lock();
            if let Some(b) = all.iter().find(|b| path.starts_with(&b.path)) {
                let s = if b.path == path { format!("{name} is synced already.") } else { format!("{name} is synced already, as part of {}.", b.path.display()) };
                drop(all);
                self.backups.go.notify_one();
                return Err(s);
            }
            if with.is_some_and(|w| all.iter().any(|b| b.folder == w)) {
                return Err("That folder on the shelf is synced with another one already.".into());
            }
            let with = with.filter(|w| self.look(|ix| ix.is_dir(*w) && !ix.in_trash(*w)));
            let folder = if let Some(w) = with {
                w
            } else {
                let mut c = self.change();
                let there = crate::model::clean_name(&name).and_then(|n| c.st.index.child(Id::ROOT, &n)).filter(|i| i.is_dir()).map(|i| i.id);
                match there {
                    // Two folders of the same name mustn't get mixed up.
                    Some(id) if !all.iter().any(|b| b.folder == id) => id,
                    _ => {
                        let i = c.st.index.new_item(Id::ROOT, &name, None);
                        c.st.index.put(i, true)
                    }
                }
            };
            self.backups.db.lock().execute("INSERT OR REPLACE INTO roots VALUES(?,?)", params![path.as_os_str().as_bytes(), folder.0]).map_err(|e| e.to_string())?;
            all.push(Backup { path, folder, ..Default::default() });
        }
        self.backups.go.notify_one();
        self.tell();
        Ok(())
    }

    /// What's on the shelf stays there.
    pub fn stop_backup(&self, path: &Path) {
        self.backups.all.lock().retain(|b| b.path != path);
        let db = self.backups.db.lock();
        let p = path.as_os_str().as_bytes();
        let _ = db.execute("DELETE FROM roots WHERE path=?", [p]).and_then(|_| db.execute("DELETE FROM files WHERE root=?", [p]));
        drop(db);
        self.tell();
    }

    pub(super) async fn run_backups(self: Arc<Self>) {
        let mut ready = self.ready.subscribe();
        // Only then it's known what's on the shelf already.
        if ready.wait_for(|r| *r).await.is_err() {
            return;
        }
        loop {
            let woken = self.backups.go.notified();
            let (e, began) = (self.clone(), Instant::now());
            let soon = tokio::task::spawn_blocking(move || e.look_at_backups()).await.unwrap_or(false);
            // Large folders on slow disks are left in peace for longer.
            let wait = if soon { Duration::from_secs(6) } else { EVERY }.max(began.elapsed() * 50);
            tokio::select! {
                _ = woken => {}
                _ = tokio::time::sleep(wait) => {}
            }
        }
    }

    /// One round through all folders. Whether another is wanted soon.
    pub(super) fn look_at_backups(&self) -> bool {
        let _turn = self.backups.turn.lock();
        let mut soon = false;
        for b in self.backups() {
            let first = !b.looked && b.files == 0;
            let r = self.look_at(&b);
            if let Ok(r) = &r {
                soon |= r.unsettled;
                if r.new + r.changed > 0 {
                    self.go_up.notify_waiters();
                    self.go_up.notify_one();
                }
                let name = b.path.file_name().unwrap_or_default().to_string_lossy().into_owned();
                let files = |n: u32| if n == 1 { "1 file".to_string() } else { format!("{n} files") };
                if first {
                    self.say(match (r.new, r.there) {
                        (0, 0) => format!("{name} is synced from now on: what changes in it goes up by itself."),
                        (0, _) => format!("{name} is synced from now on. Everything in it is on the shelf already."),
                        (n, 0) => format!("{name} is synced from now on. {} to go up.", files(n)),
                        (n, t) => format!("{name} is synced from now on. {} to go up, {t} on the shelf already.", files(n)),
                    });
                }
            }
            self.backups.set(&b.path, |x| match r {
                Ok(r) => (x.files, x.bad, x.problem, x.looked) = (r.files, r.bad, None, true),
                Err(s) => (x.problem, x.looked) = (Some(s), true),
            });
        }
        self.tell();
        soon
    }

    fn look_at(&self, b: &Backup) -> Result<Round, String> {
        if !self.look(|ix| ix.get(b.folder).is_some_and(|i| i.is_dir()) && !ix.in_trash(b.folder)) {
            return Err("Its folder on the shelf was deleted.".into());
        }
        match std::fs::metadata(&b.path) {
            Ok(m) if m.is_dir() => {}
            _ => return Err("It isn't there right now.".into()),
        }
        let known = self.backups.known(&b.path).map_err(|e| e.to_string())?;
        let mut skip = shown();
        skip.push(self.dir.clone());
        let mut r = Round::default();
        let mut seen: Vec<(PathBuf, Known)> = vec![];
        // All files of the shelf by what they are, made when first needed.
        let mut there: Option<HashMap<(String, u64, i64), Id>> = None;
        let mut left = vec![PathBuf::new()];
        while let Some(at) = left.pop() {
            // Stopped meanwhile.
            if !self.backups.all.lock().iter().any(|x| x.path == b.path) {
                return Ok(r);
            }
            let Ok(list) = std::fs::read_dir(b.path.join(&at)) else {
                r.bad += 1;
                continue;
            };
            let mut list: Vec<_> = list.flatten().collect();
            list.sort_by_key(|e| e.file_name());
            for f in list {
                let (path, name) = (f.path(), f.file_name());
                let rel = at.join(&name);
                // Links aren't followed.
                let Ok(kind) = f.file_type() else { continue };
                if passing(&name) || skip.contains(&path) {
                    continue;
                }
                if kind.is_dir() {
                    left.push(rel);
                    continue;
                }
                if !kind.is_file() {
                    continue;
                }
                let Ok(m) = f.metadata() else { continue };
                let stamp = Stamp::of(&m);
                r.files += 1;
                let was = known.get(&rel);
                if was.is_some_and(|w| w.0 == stamp) {
                    continue;
                }
                if (0..SETTLED).contains(&(now() - stamp.millis())) {
                    r.unsettled = true;
                    continue;
                }
                if std::fs::File::open(&path).is_err() {
                    r.bad += 1;
                    continue;
                }
                let Some(clean) = crate::model::clean_name(&name.to_string_lossy()) else {
                    r.bad += 1;
                    continue;
                };
                if was.is_none() && there.is_none() {
                    there = Some(self.look(|ix| ix.all().filter(|i| !i.is_dir() && !i.dead && i.trashed == 0 && !ix.in_trash(i.id)).map(|i| ((i.name.clone(), i.size(), i.modified), i.id)).collect()));
                }
                let twin = there.as_ref().and_then(|t| t.get(&(clean, stamp.size, stamp.millis())).copied());
                if let Some(id) = self.take(b.folder, &path, &rel, stamp, was, twin, &mut r) {
                    seen.push((rel, (stamp, id)));
                }
                if seen.len() >= 200 {
                    self.backups.note(&b.path, &std::mem::take(&mut seen)).map_err(|e| e.to_string())?;
                }
            }
        }
        self.backups.note(&b.path, &seen).map_err(|e| e.to_string())?;
        Ok(r)
    }

    /// Puts one file in the queue, if that's needed.
    #[allow(clippy::too_many_arguments)]
    fn take(&self, folder: Id, path: &Path, rel: &Path, stamp: Stamp, was: Option<&Known>, twin: Option<Id>, r: &mut Round) -> Option<Id> {
        let mut c = self.change();
        let st = &mut *c.st;
        let same = |st: &State, id: Id, s: &Stamp| st.content(id).is_some_and(|c| c.size == s.size) && st.index.get(id).is_some_and(|i| i.modified == s.millis());
        if let Some((old, id)) = was
            && st.index.get(*id).is_some_and(|i| !i.is_dir())
            && !st.index.in_trash(*id)
        {
            let id = *id;
            if same(st, id, &stamp) {
                return Some(id);
            }
            if self.works.lock().contains_key(&id) {
                // Open for writing on the shelf: later.
                r.unsettled = true;
                return None;
            }
            // Still what was sent, and in the backup's own folder. Else it's
            // somebody's own version, and this one goes beside it.
            let ours = st.here.get(&id).and_then(|h| h.pending.as_ref()).is_some_and(|p| matches!(&p.source, Source::File { path: p, .. } if p == path));
            if st.index.is_within(id, folder) && (ours || same(st, id, old)) {
                self.send(st, id, path, stamp);
                r.changed += 1;
                return Some(id);
            }
        }
        if was.is_none()
            && let Some(id) = twin
        {
            r.there += 1;
            return Some(id);
        }
        let up = rel.parent().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
        let to = st.index.folders(folder, &up);
        let mut i = st.index.new_item(to, &rel.file_name()?.to_string_lossy(), Some(Content::new(stamp.size, self.part_blocks)));
        i.modified = stamp.millis();
        let id = st.index.put(i, false);
        self.send(st, id, path, stamp);
        r.new += 1;
        Some(id)
    }

    /// What's at `path` becomes the content of an item, once it's up.
    fn send(&self, st: &mut State, id: Id, path: &Path, stamp: Stamp) {
        let content = Content::new(stamp.size, self.part_blocks);
        if let Some(old) = st.here.get(&id).and_then(|h| h.pending.clone()) {
            st.add_litter(old.content.parts.iter().map(|p| p.msg));
            self.forget_content(&old.content);
        }
        let up = st.index.get(id).is_some_and(|i| i.is_up());
        let c = content.clone();
        st.index.edit(id, false, |i| {
            i.modified = stamp.millis();
            // Never up before: there's nothing older to fall back on.
            if !up {
                i.content = Some(c);
            }
        });
        st.set_here(id, |h| h.pending = Some(Pending { content, source: Source::File { path: path.into(), stamp }, going: None, queued: now(), paused: false, failed: None, from: 0 }));
    }
}
