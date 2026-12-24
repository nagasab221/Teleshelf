//! Files that are still where they were added from. As long as they're what
//! went up, they're read there, and not fetched or kept a second time.

use super::*;
use std::collections::HashSet;

/// Where an original is, and what it was like when it went up.
pub type Origin = (PathBuf, Stamp);

impl State {
    pub(super) fn set_origin(&self, sid: Id, path: &Path, s: Stamp) {
        self.index.set_origin(sid, path, (s.size, s.mtime, s.nanos));
    }
    /// The original, if it's there and unchanged.
    pub(super) fn good_origin(&self, c: &Content) -> Option<Origin> {
        let (path, (size, mtime, nanos)) = self.index.origin(c.sid)?;
        let stamp = Stamp { size, mtime, nanos };
        (still(&path, stamp, c.size) == Some(true)).then_some((path, stamp))
    }
}

/// Whether a file is what it was. `None` if its folder isn't there either:
/// it may be on a disk that's not plugged in.
fn still(path: &Path, was: Stamp, size: u64) -> Option<bool> {
    match std::fs::metadata(path) {
        Ok(m) => Some(m.is_file() && was.size == size && Stamp::of(&m) == was),
        Err(_) if path.parent().is_some_and(Path::is_dir) => Some(false),
        Err(_) => None,
    }
}

impl Engine {
    /// The original of something, if it's there and unchanged. Looks at the
    /// disk: not for the window's thread.
    pub(super) fn origin(&self, c: &Content) -> Option<PathBuf> {
        let (path, (size, mtime, nanos)) = self.st.lock().index.origin(c.sid)?;
        let good = still(&path, Stamp { size, mtime, nanos }, c.size);
        if good == Some(true) {
            self.near.lock().insert(c.sid);
            return Some(path);
        }
        self.near.lock().remove(&c.sid);
        if good == Some(false) {
            self.st.lock().index.drop_origin(c.sid);
        }
        None
    }

    /// The original of a file, for other programs. Looks at the disk.
    pub fn original(&self, id: Id) -> Option<PathBuf> {
        let pending = self.st.lock().here.get(&id).and_then(|h| h.pending.as_ref()).and_then(|p| match &p.source {
            Source::File { path, .. } => Some(path.clone()),
            _ => None,
        });
        pending.filter(|p| p.is_file()).or_else(|| self.origin(&self.content(id)?))
    }

    /// Whether the original was there when it was last looked at.
    pub(super) fn is_near(&self, sid: Id) -> bool {
        self.near.lock().contains(&sid)
    }

    /// Looks again whether the originals of these are there, as they may have
    /// been moved, or be on a disk that was plugged in or out. Not for the
    /// window's thread.
    pub fn look_near(&self, ids: &[Id]) {
        // A disk that doesn't answer shouldn't hold up more than one.
        if self.looking_near.swap(true, Relaxed) {
            return;
        }
        let mut other = false;
        for id in ids {
            let Some(c) = self.content(*id).filter(Content::is_up) else { continue };
            let was = self.is_near(c.sid);
            other |= self.origin(&c).is_some() != was;
        }
        self.looking_near.store(false, Relaxed);
        if other {
            self.near_turn.fetch_add(1, Relaxed);
            self.tell();
        }
    }

    /// The folder on this computer that a folder on the shelf was copied from,
    /// going by the files in it. Looks at the disk.
    pub fn place_of(&self, folder: Id) -> Option<PathBuf> {
        let st = self.st.lock();
        let deep = st.index.chain(folder).len();
        let name = &st.index.get(folder)?.name;
        let files = st.index.below(folder).into_iter().filter_map(|id| st.index.get(id)).filter(|i| !i.is_dir());
        for i in files.take(200) {
            let path = match st.here.get(&i.id).and_then(|h| h.pending.as_ref()).map(|p| &p.source) {
                Some(Source::File { path, .. }) => Some(path.clone()),
                _ => i.content.as_ref().and_then(|c| st.index.origin(c.sid)).map(|o| o.0),
            };
            let Some(path) = path else { continue };
            let mut at = path.as_path();
            // Up as many as it lies below, if they're called the same.
            let same = st.index.chain(i.id)[deep..].iter().rev().all(|x| {
                let same = at.file_name().is_some_and(|n| n.to_string_lossy() == x.name);
                at = at.parent().unwrap_or(at);
                same
            });
            if same && at.file_name().is_some_and(|n| n.to_string_lossy() == *name) && at.is_dir() {
                return Some(at.into());
            }
        }
        None
    }

    /// Goes through all of them once, and looks for those that went up before
    /// this was kept track of: beside others whose place is known.
    pub(super) fn find_origins(&self) {
        // Before the state is locked: whoever adds a folder does it the other
        // way round, and the two would wait for each other forever.
        let backups = self.backups();
        let (known, places, files) = {
            let st = self.st.lock();
            let known: HashMap<Id, Origin> = st.index.origins().into_iter().map(|(id, p, (size, mtime, nanos))| (id, (p, Stamp { size, mtime, nanos }))).collect();
            let up: Vec<&Item> = st.index.all().filter(|i| !i.is_dir() && i.is_up() && !i.dead).collect();
            let mut places: HashMap<Id, HashSet<PathBuf>> = HashMap::new();
            let mut learn = |id: Id, path: &Path| {
                let mut at = path;
                for i in st.index.chain(id).into_iter().rev() {
                    if at.file_name().is_none_or(|n| n.to_string_lossy() != i.name) {
                        break;
                    }
                    if i.is_dir() {
                        places.entry(i.id).or_default().insert(at.into());
                    }
                    let Some(p) = at.parent() else { break };
                    at = p;
                }
            };
            for (id, h) in &st.here {
                if let Some(Pending { source: Source::File { path, .. }, .. }) = &h.pending {
                    learn(*id, path);
                }
            }
            for i in &up {
                if let Some((p, _)) = i.content.as_ref().and_then(|c| known.get(&c.sid)) {
                    learn(i.id, p);
                }
            }
            for b in backups {
                places.entry(b.folder).or_default().insert(b.path);
            }
            // What's to be looked at: the content, when it was changed, and
            // where it might be.
            let files: Vec<(Content, i64, Vec<PathBuf>)> = up
                .iter()
                .filter_map(|i| {
                    let c = i.content.clone()?;
                    let mut maybe = vec![];
                    if !known.contains_key(&c.sid) {
                        let chain = st.index.chain(i.id);
                        let n = chain.iter().rposition(|f| places.contains_key(&f.id))?;
                        let rel: PathBuf = chain[n + 1..].iter().map(|f| f.name.as_str()).collect();
                        maybe = places[&chain[n].id].iter().map(|d| d.join(&rel)).collect();
                    }
                    Some((c, i.modified, maybe))
                })
                .collect();
            (known, places.len(), files)
        };
        if places == 0 && known.is_empty() {
            return;
        }
        let there: HashSet<Id> = files.iter().map(|f| f.0.sid).collect();
        for (c, modified, maybe) in files {
            if known.contains_key(&c.sid) {
                self.origin(&c);
                continue;
            }
            for p in maybe {
                let Ok(m) = std::fs::metadata(&p) else { continue };
                let s = Stamp::of(&m);
                if m.is_file() && s.size == c.size && s.millis() == modified {
                    self.st.lock().set_origin(c.sid, &p, s);
                    self.near.lock().insert(c.sid);
                    break;
                }
            }
        }
        self.near_turn.fetch_add(1, Relaxed);
        self.tell();
        // Nobody asks for these any more.
        let st = self.st.lock();
        for sid in known.keys().filter(|k| !there.contains(k)) {
            st.index.drop_origin(*sid);
        }
    }
}
