//! The list of files and folders: in memory, in a small database, and as the
//! sealed copy that goes to the channel.

use crate::model::{Id, Item, clean_name, now};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Serialize, de::DeserializeOwned};
use crate::os::windows_name;
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// How long other computers have to hear that something is gone.
const REMEMBER_DEAD: i64 = 120 * 24 * 3600 * 1000;

pub struct Index {
    db: Connection,
    items: HashMap<Id, Item>,
    /// What each folder shows, by name. Without the trash.
    kids: HashMap<Id, BTreeMap<String, Id>>,
    /// The same for Windows, where it's needed.
    folds: HashMap<Id, Folds>,
    trash: BTreeSet<(i64, Id)>,
    /// Counts every change.
    pub changes: u64,
    /// Counts changes that the copy in the channel should have.
    pub shared_changes: u64,
    spots: HashMap<Id, (f64, f64)>,
}

/// To Windows, `a.txt` and `A.TXT` are one name, and some can't be at all. So
/// each folder is also kept the way Windows sees it.
#[derive(Default)]
struct Folds {
    of: HashMap<String, Vec<Id>>,
    /// How many can't be shown under their own name.
    odd: usize,
    /// All names shown, if some are odd: made when needed, and good until the
    /// list changes.
    made: RefCell<Option<(u64, Arc<Vec<(String, Id)>>)>>,
    /// Those that got a number. They keep it for as long as they're there,
    /// also once the other one is gone: whoever listed them asks for them by
    /// that name.
    given: RefCell<HashMap<Id, String>>,
}

impl Folds {
    /// Whether all are shown under their own names.
    fn is_plain(&self) -> bool {
        self.odd == 0 && self.given.borrow().is_empty()
    }
}

const FOLDS: bool = cfg!(any(windows, test));

/// The same for all names that are one name to Windows.
fn fold(name: &str) -> String {
    name.chars()
        .map(|c| {
            let mut u = c.to_uppercase();
            match (u.next(), u.next()) {
                (Some(u), None) => u,
                _ => c,
            }
        })
        .collect()
}

fn read<T: DeserializeOwned>(b: &[u8]) -> Option<T> {
    postcard::from_bytes(b).ok()
}
fn write<T: Serialize>(v: &T) -> Vec<u8> {
    postcard::to_stdvec(v).expect("can be written")
}

/// Size, and when it was changed, in seconds and nanoseconds.
pub type Seen = (u64, i64, i64);

fn place(b: Vec<u8>) -> PathBuf {
    crate::os::path_of(b)
}

impl Index {
    pub fn open(path: &Path) -> anyhow::Result<Index> {
        let db = Connection::open(path)?;
        db.busy_timeout(std::time::Duration::from_secs(5))?;
        db.pragma_update(None, "journal_mode", "WAL")?;
        db.pragma_update(None, "synchronous", "NORMAL")?;
        db.execute_batch(
            "CREATE TABLE IF NOT EXISTS items(id BLOB PRIMARY KEY, data BLOB NOT NULL) WITHOUT ROWID;
             CREATE TABLE IF NOT EXISTS here(id BLOB PRIMARY KEY, data BLOB NOT NULL) WITHOUT ROWID;
             CREATE TABLE IF NOT EXISTS meta(name TEXT PRIMARY KEY, data BLOB NOT NULL) WITHOUT ROWID;
             CREATE TABLE IF NOT EXISTS origins(sid BLOB PRIMARY KEY, path BLOB NOT NULL, size INTEGER, mtime INTEGER, nanos INTEGER) WITHOUT ROWID;
             CREATE TABLE IF NOT EXISTS spots(id BLOB PRIMARY KEY, at REAL NOT NULL, length REAL NOT NULL) WITHOUT ROWID;",
        )?;
        let format: Option<u32> = db.query_row("SELECT data FROM meta WHERE name='format'", [], |r| r.get::<_, Vec<u8>>(0)).optional()?.and_then(|b| read(&b));
        match format {
            None => {
                db.execute("INSERT INTO meta VALUES('format', ?)", [write(&1u32)])?;
            }
            Some(1) => {}
            Some(n) => anyhow::bail!("This shelf was used with a newer Teleshelf (format {n}). Update Teleshelf."),
        }
        let items: HashMap<Id, Item> = {
            let mut q = db.prepare("SELECT data FROM items")?;
            let rows = q.query_map([], |r| r.get::<_, Vec<u8>>(0))?;
            let mut m = HashMap::new();
            for b in rows {
                let i: Item = read(&b?).ok_or_else(|| anyhow::anyhow!("The file list on this computer is damaged."))?;
                m.insert(i.id, i);
            }
            m
        };
        let mut ix = Index { db, items: HashMap::new(), kids: HashMap::new(), folds: HashMap::new(), trash: BTreeSet::new(), changes: 1, shared_changes: 0, spots: HashMap::new() };
        ix.spots = ix.read_spots();
        for (_, i) in items {
            ix.place(i);
        }
        Ok(ix)
    }

    // ---- small things kept beside the list ----

    pub fn meta<T: DeserializeOwned>(&self, name: &str) -> Option<T> {
        self.db.query_row("SELECT data FROM meta WHERE name=?", [name], |r| r.get::<_, Vec<u8>>(0)).optional().ok().flatten().and_then(|b| read(&b))
    }
    pub fn set_meta<T: Serialize>(&self, name: &str, v: &T) {
        self.run(self.db.execute("INSERT OR REPLACE INTO meta VALUES(?, ?)", params![name, write(v)]));
    }
    /// What only matters on this computer, by file.
    pub fn here<T: DeserializeOwned>(&self) -> Vec<(Id, T)> {
        let Ok(mut q) = self.db.prepare("SELECT id, data FROM here") else { return vec![] };
        let Ok(rows) = q.query_map([], |r| Ok((r.get::<_, [u8; 16]>(0)?, r.get::<_, Vec<u8>>(1)?))) else { return vec![] };
        rows.flatten().filter_map(|(id, b)| Some((Id(id), read(&b)?))).collect()
    }
    pub fn set_here<T: Serialize>(&self, id: Id, v: Option<&T>) {
        self.run(match v {
            Some(v) => self.db.execute("INSERT OR REPLACE INTO here VALUES(?, ?)", params![id.0, write(v)]),
            None => self.db.execute("DELETE FROM here WHERE id=?", [id.0]),
        });
    }

    /// Where the original of some content is on this computer: size and time
    /// say whether it's still the same.
    pub fn origin(&self, sid: Id) -> Option<(PathBuf, Seen)> {
        let mut q = self.db.prepare_cached("SELECT path, size, mtime, nanos FROM origins WHERE sid=?").ok()?;
        q.query_row([sid.0], |r| Ok((place(r.get(0)?), (r.get::<_, i64>(1)? as u64, r.get(2)?, r.get(3)?)))).ok()
    }
    pub fn origins(&self) -> Vec<(Id, PathBuf, Seen)> {
        let Ok(mut q) = self.db.prepare("SELECT sid, path, size, mtime, nanos FROM origins") else { return vec![] };
        let Ok(rows) = q.query_map([], |r| Ok((Id(r.get(0)?), place(r.get(1)?), (r.get::<_, i64>(2)? as u64, r.get(3)?, r.get(4)?)))) else { return vec![] };
        rows.flatten().collect()
    }
    pub fn set_origin(&self, sid: Id, path: &Path, s: Seen) {
        self.run(self.db.execute("INSERT OR REPLACE INTO origins VALUES(?,?,?,?,?)", params![sid.0, crate::os::bytes_of(path), s.0 as i64, s.1, s.2]));
    }
    pub fn drop_origin(&self, sid: Id) {
        self.run(self.db.execute("DELETE FROM origins WHERE sid=?", [sid.0]));
    }

    fn read_spots(&self) -> HashMap<Id, (f64, f64)> {
        let Ok(mut q) = self.db.prepare("SELECT id, at, length FROM spots") else { return HashMap::new() };
        let Ok(rows) = q.query_map([], |r| Ok((Id(r.get(0)?), (r.get(1)?, r.get(2)?)))) else { return HashMap::new() };
        rows.flatten().collect()
    }
    /// Where someone stopped in a film or recording, and how long that is, in
    /// seconds.
    pub fn spot(&self, id: Id) -> Option<(f64, f64)> {
        self.spots.get(&id).copied()
    }
    pub fn set_spot(&mut self, id: Id, spot: Option<(f64, f64)>) {
        match spot {
            Some(s) => {
                self.spots.insert(id, s);
                self.run(self.db.execute("INSERT OR REPLACE INTO spots VALUES(?,?,?)", params![id.0, s.0, s.1]));
            }
            None if self.spots.remove(&id).is_some() => self.run(self.db.execute("DELETE FROM spots WHERE id=?", [id.0])),
            None => {}
        }
    }

    fn run(&self, r: rusqlite::Result<usize>) {
        if let Err(e) = r {
            // The disk is full or gone. What's in memory still goes to the channel.
            eprintln!("teleshelf: the file list couldn't be saved: {e}");
        }
    }

    /// Many changes at once, saved together.
    pub fn together<R>(&mut self, f: impl FnOnce(&mut Index) -> R) -> R {
        let _ = self.db.execute_batch("SAVEPOINT together");
        let r = f(self);
        if let Err(e) = self.db.execute_batch("RELEASE together") {
            eprintln!("teleshelf: the file list couldn't be saved: {e}");
        }
        r
    }

    // ---- looking ----

    pub fn get(&self, id: Id) -> Option<&Item> {
        self.items.get(&id).filter(|i| !i.dead)
    }
    pub fn raw(&self, id: Id) -> Option<&Item> {
        self.items.get(&id)
    }
    pub fn is_dir(&self, id: Id) -> bool {
        id == Id::ROOT || id.is_hidden_place() || self.get(id).is_some_and(Item::is_dir)
    }
    pub fn child(&self, parent: Id, name: &str) -> Option<&Item> {
        self.kids.get(&parent)?.get(name).and_then(|id| self.items.get(id))
    }
    pub fn children(&self, parent: Id) -> impl Iterator<Item = &Item> {
        self.kids.get(&parent).into_iter().flat_map(|k| k.values()).filter_map(|id| self.items.get(id))
    }
    pub fn child_count(&self, parent: Id) -> usize {
        self.kids.get(&parent).map_or(0, BTreeMap::len)
    }
    /// Newest first.
    pub fn trash(&self) -> impl Iterator<Item = &Item> {
        self.trash.iter().rev().filter_map(|(_, id)| self.items.get(id))
    }
    /// All files and folders of the person's.
    pub fn all(&self) -> impl Iterator<Item = &Item> {
        self.every().filter(|i| !i.parent.is_hidden_place())
    }
    /// With what's hidden. For whoever decides what in the channel, or on
    /// the disk, is still needed.
    pub fn every(&self) -> impl Iterator<Item = &Item> {
        self.items.values().filter(|i| !i.dead)
    }
    /// The item and everything below it.
    pub fn below(&self, id: Id) -> Vec<Id> {
        let mut out = vec![id];
        let mut at = 0;
        while at < out.len() {
            if let Some(k) = self.kids.get(&out[at]) {
                out.extend(k.values());
            }
            at += 1;
        }
        out
    }
    /// From the top folder down to the item itself.
    pub fn chain(&self, id: Id) -> Vec<&Item> {
        let mut out = vec![];
        let mut at = id;
        while let Some(i) = self.items.get(&at) {
            out.push(i);
            at = i.parent;
            if out.len() > 500 {
                break;
            }
        }
        out.reverse();
        out
    }
    pub fn path(&self, id: Id) -> String {
        self.chain(id).iter().map(|i| i.name.as_str()).collect::<Vec<_>>().join("/")
    }
    pub fn find(&self, path: &str) -> Option<Id> {
        path.split('/').filter(|p| !p.is_empty()).try_fold(Id::ROOT, |at, name| self.child(at, name).map(|i| i.id))
    }
    pub fn in_trash(&self, id: Id) -> bool {
        self.chain(id).iter().any(|i| i.trashed != 0)
    }
    pub fn is_within(&self, id: Id, folder: Id) -> bool {
        folder == Id::ROOT || self.chain(id).iter().any(|i| i.id == folder)
    }

    /// `name`, or "name (2)" and so on if there is one already.
    pub fn free_name(&self, parent: Id, name: &str, but: Option<Id>) -> String {
        let taken = |n: &str| self.kids.get(&parent).and_then(|k| k.get(n)).is_some_and(|id| Some(*id) != but);
        if !taken(name) {
            return name.into();
        }
        let dir = but.and_then(|b| self.items.get(&b)).is_some_and(Item::is_dir);
        let (stem, end) = match name.rfind('.') {
            Some(at) if at > 0 && !dir && name.len() - at <= 12 => name.split_at(at),
            _ => (name, ""),
        };
        (2..).map(|n| format!("{stem} ({n}){end}")).find(|n| !taken(n)).expect("there are enough numbers")
    }

    // ---- the way Windows sees it ----

    fn fold_in(&mut self, i: &Item) {
        if FOLDS {
            let n = windows_name(&i.name);
            let f = self.folds.entry(i.parent).or_default();
            let l = f.of.entry(fold(&n)).or_default();
            f.odd += (n != i.name) as usize + !l.is_empty() as usize;
            l.push(i.id);
        }
    }
    fn unfold(&mut self, i: &Item) {
        if FOLDS && let Some(f) = self.folds.get_mut(&i.parent) {
            let n = windows_name(&i.name);
            let key = fold(&n);
            let Some(l) = f.of.get_mut(&key) else { return };
            l.retain(|id| *id != i.id);
            f.given.borrow_mut().remove(&i.id);
            f.odd -= (n != i.name) as usize + !l.is_empty() as usize;
            if l.is_empty() {
                f.of.remove(&key);
            }
        }
    }

    /// What a folder shows on Windows, always in the same order.
    pub fn windows_names(&self, parent: Id) -> Arc<Vec<(String, Id)>> {
        let Some(f) = self.folds.get(&parent) else { return Default::default() };
        if let Some((at, l)) = &*f.made.borrow()
            && *at == self.changes
        {
            return l.clone();
        }
        let mut all: Vec<&Item> = self.children(parent).collect();
        let mut l: Vec<(String, Id)> = vec![];
        if f.is_plain() {
            l.extend(all.into_iter().map(|i| (i.name.clone(), i.id)));
        } else {
            let mut given = f.given.borrow_mut();
            let mut taken: std::collections::HashSet<String> = given.values().map(|n| fold(n)).collect();
            // Those that can keep their name come first, and of two that are
            // one to Windows, the older one.
            all.sort_by_key(|i| (i.added, i.id));
            all.retain(|i| {
                let keeps = given.contains_key(&i.id) || windows_name(&i.name) == i.name && taken.insert(fold(&i.name));
                if keeps {
                    l.push((given.get(&i.id).unwrap_or(&i.name).clone(), i.id));
                }
                !keeps
            });
            for i in all {
                let mut n = windows_name(&i.name).into_owned();
                if !taken.insert(fold(&n)) {
                    let (stem, end) = match n.rfind('.') {
                        Some(at) if at > 0 && !i.is_dir() && n.len() - at <= 12 => n.split_at(at),
                        _ => (&n[..], ""),
                    };
                    // Long ones have to make room for the number.
                    let mut stem = stem.to_string();
                    while stem.encode_utf16().count() + end.encode_utf16().count() > 244 {
                        stem.pop();
                    }
                    n = (2..).map(|k| format!("{stem} ({k}){end}")).find(|n| !taken.contains(&fold(n))).expect("there are enough numbers");
                    taken.insert(fold(&n));
                    given.insert(i.id, n.clone());
                }
                l.push((n, i.id));
            }
        }
        l.sort();
        let l = Arc::new(l);
        *f.made.borrow_mut() = Some((self.changes, l.clone()));
        l
    }

    /// What goes by this name there.
    pub fn windows_child(&self, parent: Id, name: &str) -> Option<Id> {
        let f = self.folds.get(&parent)?;
        let key = fold(name);
        if f.is_plain() {
            return f.of.get(&key)?.first().copied();
        }
        self.windows_names(parent).iter().find(|(n, _)| fold(n) == key).map(|x| x.1)
    }

    /// What an item is called there.
    pub fn windows_name(&self, id: Id) -> Option<String> {
        let i = self.get(id)?;
        if self.folds.get(&i.parent)?.is_plain() {
            return Some(i.name.clone());
        }
        self.windows_names(i.parent).iter().find(|x| x.1 == id).map(|x| x.0.clone())
    }

    /// From the top of the shelf.
    pub fn windows_path(&self, id: Id) -> PathBuf {
        self.chain(id).iter().filter_map(|i| self.windows_name(i.id)).collect()
    }
    pub fn windows_find(&self, path: &Path) -> Option<Id> {
        path.components().try_fold(Id::ROOT, |at, c| match c {
            std::path::Component::Normal(n) => self.windows_child(at, n.to_str()?),
            std::path::Component::RootDir | std::path::Component::CurDir => Some(at),
            _ => None,
        })
    }

    // ---- changing ----

    fn unplace(&mut self, id: Id) -> Option<Item> {
        let i = self.items.remove(&id)?;
        if let Some(k) = self.kids.get_mut(&i.parent)
            && k.get(&i.name) == Some(&id)
        {
            k.remove(&i.name);
            self.unfold(&i);
        }
        self.trash.remove(&(i.trashed, id));
        Some(i)
    }

    /// Puts an item in its place in memory. Its name may change to stay unique.
    fn place(&mut self, mut i: Item) -> Id {
        let id = i.id;
        if !i.dead && i.trashed == 0 {
            i.name = self.free_name(i.parent, &i.name, Some(id));
            self.kids.entry(i.parent).or_default().insert(i.name.clone(), id);
            self.fold_in(&i);
        } else if !i.dead {
            self.trash.insert((i.trashed, id));
        }
        self.items.insert(id, i);
        id
    }

    fn save(&mut self, id: Id, shared: bool) {
        self.changes += 1;
        self.shared_changes += shared as u64;
        if let Some(i) = self.items.get(&id) {
            self.run(self.db.execute("INSERT OR REPLACE INTO items VALUES(?, ?)", params![id.0, write(i)]));
        }
    }

    /// Adds an item, or replaces the one with its id.
    pub fn put(&mut self, i: Item, shared: bool) -> Id {
        self.unplace(i.id);
        let id = self.place(i);
        self.save(id, shared);
        id
    }

    /// Changes an item and notes when. `shared` if other computers should know.
    pub fn edit<R>(&mut self, id: Id, shared: bool, f: impl FnOnce(&mut Item) -> R) -> Option<R> {
        if self.items.get(&id)?.dead {
            return None;
        }
        let mut i = self.unplace(id)?;
        let r = f(&mut i);
        if shared {
            i.rev = now().max(i.rev + 1);
        }
        self.place(i);
        self.save(id, shared);
        Some(r)
    }

    pub fn forget(&mut self, id: Id) {
        self.set_spot(id, None);
        self.unplace(id);
        self.kids.remove(&id);
        self.folds.remove(&id);
        self.changes += 1;
        self.run(self.db.execute("DELETE FROM items WHERE id=?", [id.0]));
    }

    pub fn new_item(&self, parent: Id, name: &str, content: Option<crate::model::Content>) -> Item {
        let t = now();
        Item { id: Id::new(), parent, name: clean_name(name).unwrap_or_else(|| "unnamed".into()), content, modified: t, added: t, rev: t, trashed: 0, dead: false, pinned: false, look: None }
    }

    /// Finds or makes the folders of a path.
    pub fn folders(&mut self, from: Id, path: &str) -> Id {
        path.split('/').filter_map(clean_name).fold(from, |at, name| match self.child(at, &name) {
            Some(i) if i.is_dir() => i.id,
            _ => {
                let i = self.new_item(at, &name, None);
                self.put(i, true)
            }
        })
    }

    // ---- the copy in the channel ----

    /// Everything other computers can use: folders, and files that are up.
    pub fn list(&self) -> Vec<u8> {
        Index::pack(&self.shared().collect::<Vec<_>>())
    }
    pub fn shared(&self) -> impl Iterator<Item = &Item> {
        let old = now() - REMEMBER_DEAD;
        self.items.values().filter(move |i| if i.dead { i.rev > old } else { i.is_up() })
    }

    pub fn pack(l: &[&Item]) -> Vec<u8> {
        let mut b = vec![1];
        b.extend(zstd::encode_all(&write(&l)[..], 6).expect("compressing in memory works"));
        b
    }

    pub fn read_list(b: &[u8]) -> Option<Vec<Item>> {
        if b.first() != Some(&1) {
            return None;
        }
        read(&zstd::decode_all(&b[1..]).ok()?)
    }

    /// Takes in a list from the channel: for each item, whichever is newer
    /// stays. Returns the messages nobody needs any more.
    pub fn merge(&mut self, list: Vec<Item>) -> Vec<i32> {
        self.together(|ix| {
            let mut litter = vec![];
            let msgs = |i: &Item| i.content.iter().flat_map(|c| c.parts.iter().map(|p| p.msg)).collect::<Vec<_>>();
            let mut names: Vec<Item> = vec![];
            for theirs in list {
                match ix.items.get(&theirs.id) {
                    Some(ours) if ours.rev >= theirs.rev => {
                        if ours.rev > theirs.rev {
                            let keep = msgs(ours);
                            litter.extend(msgs(&theirs).into_iter().filter(|m| !keep.contains(m)));
                        }
                    }
                    Some(ours) => {
                        let keep = msgs(&theirs);
                        litter.extend(msgs(ours).into_iter().filter(|m| !keep.contains(m)));
                        names.push(theirs);
                    }
                    None => names.push(theirs),
                }
            }
            // Out of the way first, so that names that moved around don't clash.
            for i in &names {
                ix.unplace(i.id);
            }
            names.sort_by_key(|i| (i.added, i.id));
            for i in names {
                let id = ix.place(i);
                ix.save(id, false);
            }
            ix.untangle();
            litter
        })
    }

    /// Two computers may have moved folders into each other, or a folder may
    /// be gone that the other put something in. Nothing gets lost: it goes to
    /// the top.
    pub fn untangle(&mut self) {
        let mut good = std::collections::HashSet::from([Id::ROOT, Id::OWN, Id::ALBUMS, Id::MEMBERS]);
        let mut lost = vec![];
        for &start in self.items.keys() {
            let (mut at, mut seen) = (start, vec![]);
            while !good.contains(&at) {
                let next = self.items.get(&at).filter(|i| !i.dead && (at == start || i.is_dir())).map(|i| i.parent);
                match next {
                    Some(p) if !seen.contains(&at) => {
                        seen.push(at);
                        at = p;
                    }
                    // The one whose folder is missing, or that closes the ring.
                    _ => {
                        if let Some(&l) = seen.last() {
                            lost.push(l);
                            good.insert(l);
                        }
                        break;
                    }
                }
            }
            good.extend(seen);
        }
        lost.sort();
        lost.dedup();
        for id in lost {
            if self.items.get(&id).is_some_and(|i| !i.dead) {
                self.edit(id, true, |i| i.parent = Id::ROOT);
            }
        }
    }

    /// Drops what has been gone for long enough.
    pub fn tidy(&mut self) {
        let old = now() - REMEMBER_DEAD;
        let gone: Vec<Id> = self.items.values().filter(|i| i.dead && i.rev < old).map(|i| i.id).collect();
        gone.into_iter().for_each(|id| self.forget(id));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// On every system, so that a shelf looks the same wherever it's made.
    #[test]
    fn windows_finds_every_file_under_one_name() {
        let d = crate::test_dir();
        let mut ix = Index::open(&d.path().join("a.db")).unwrap();
        let put = |ix: &mut Index, name: &str| {
            let mut i = ix.new_item(Id::ROOT, "x", Some(crate::model::Content::new(0, 3)));
            i.name = name.into();
            i.added = ix.changes as i64;
            ix.put(i, true)
        };
        let names = |ix: &Index| ix.windows_names(Id::ROOT).iter().map(|x| x.0.clone()).collect::<Vec<_>>();
        let a = put(&mut ix, "Notes.txt");
        assert_eq!((names(&ix), ix.windows_child(Id::ROOT, "NOTES.TXT")), (vec!["Notes.txt".to_string()], Some(a)));
        let b = put(&mut ix, "notes.txt");
        let c = put(&mut ix, "a:b");
        let e = put(&mut ix, "a_b");
        let g = put(&mut ix, "notes (2).txt");
        // Whoever can keep the true name does.
        assert_eq!(names(&ix), ["Notes.txt", "a_b", "a_b (2)", "notes (2).txt", "notes (3).txt"]);
        for (id, name) in [(a, "Notes.txt"), (b, "notes (3).txt"), (c, "a_b (2)"), (e, "a_b"), (g, "notes (2).txt")] {
            assert_eq!((ix.windows_name(id).as_deref(), ix.windows_child(Id::ROOT, &name.to_uppercase())), (Some(name), Some(id)));
            assert_eq!(ix.windows_find(&ix.windows_path(id)), Some(id));
        }
        // One goes: the others keep the names they were seen by.
        ix.edit(a, true, |i| i.trashed = 5);
        assert_eq!(ix.windows_child(Id::ROOT, "notes (3).txt"), Some(b));
        assert_eq!(ix.windows_child(Id::ROOT, "Notes.txt"), None);
        ix.edit(b, true, |i| i.name = "other".into());
        ix.forget(c);
        assert_eq!(names(&ix), ["a_b", "notes (2).txt", "other"]);
        assert!(ix.folds[&Id::ROOT].is_plain());
        // Nothing with a path in it, whatever it's called.
        put(&mut ix, "..\\..\\x");
        assert_eq!(ix.windows_child(Id::ROOT, "..\\..\\x"), None);
        assert!(ix.windows_child(Id::ROOT, ".._.._x").is_some());
    }
    use crate::model::{Content, PART_BLOCKS, Part};

    fn index() -> (tempfile::TempDir, Index) {
        let d = crate::test_dir();
        let i = Index::open(&d.path().join("l.db")).unwrap();
        (d, i)
    }
    fn file(ix: &mut Index, parent: Id, name: &str, msg: i32) -> Id {
        let mut c = Content::new(10, PART_BLOCKS);
        if msg > 0 {
            c.parts.push(Part { msg, bytes: 50, hash: [0; 32] });
        }
        let i = ix.new_item(parent, name, Some(c));
        ix.put(i, true)
    }

    #[test]
    fn names_stay_unique_and_paths_work() {
        let (d, mut ix) = index();
        let films = ix.folders(Id::ROOT, "Media/Films");
        let a = file(&mut ix, films, "a.tar.gz", 1);
        let b = file(&mut ix, films, "a.tar.gz", 2);
        assert_eq!(ix.path(a), "Media/Films/a.tar.gz");
        assert_eq!(ix.path(b), "Media/Films/a.tar (2).gz");
        assert_eq!(ix.find("/Media/Films/a.tar.gz"), Some(a));
        assert_eq!(ix.folders(Id::ROOT, "Media/Films"), films);
        ix.edit(a, true, |i| i.trashed = 5);
        assert_eq!(ix.child_count(films), 1);
        assert_eq!(ix.trash().map(|i| i.id).collect::<Vec<_>>(), [a]);
        ix.edit(b, true, |i| i.name = "a.tar.gz".into());
        ix.edit(a, true, |i| i.trashed = 0);
        assert_eq!(ix.get(a).unwrap().name, "a.tar (2).gz");
        drop(ix);
        let ix = Index::open(&d.path().join("l.db")).unwrap();
        assert_eq!(ix.find("Media/Films/a.tar.gz"), Some(b));
        assert_eq!(ix.find("Media/Films/a.tar (2).gz"), Some(a));
    }

    #[test]
    fn two_computers_agree() {
        let (_d, mut a) = index();
        let (_e, mut b) = index();
        let docs = a.folders(Id::ROOT, "Docs");
        let f = file(&mut a, docs, "x.txt", 1);
        file(&mut a, docs, "still going up.bin", 0);
        assert!(b.merge(Index::read_list(&a.list()).unwrap()).is_empty());
        assert_eq!(b.find("Docs/x.txt"), Some(f));
        assert_eq!(b.child_count(docs), 1);
        // One renames, the other changes the file later: the later one wins as a whole.
        a.edit(f, true, |i| i.name = "y.txt".into());
        b.edit(f, true, |i| {
            i.rev += 100_000;
            i.content.as_mut().unwrap().parts[0].msg = 9;
        });
        let (la, lb) = (a.list(), b.list());
        assert_eq!(a.merge(Index::read_list(&lb).unwrap()), [1]);
        assert_eq!(b.merge(Index::read_list(&la).unwrap()), [1]);
        assert_eq!(a.get(f), b.get(f));
        // Deleted on one side stays deleted.
        b.edit(f, true, |i| {
            i.dead = true;
            i.content = None
        });
        a.merge(Index::read_list(&b.list()).unwrap());
        assert!(a.get(f).is_none() && a.find("Docs/x.txt").is_none());
    }

    #[test]
    fn nothing_is_lost_in_a_tangle() {
        let (_d, mut a) = index();
        let x = a.folders(Id::ROOT, "x");
        let y = a.folders(Id::ROOT, "y");
        let f = file(&mut a, y, "f", 1);
        a.edit(x, true, |i| i.parent = y);
        a.edit(y, true, |i| i.parent = x);
        let g = file(&mut a, Id([9; 16]), "orphan", 2);
        a.untangle();
        assert!(a.path(f).ends_with("y/f"));
        assert_eq!(a.path(g), "orphan");
        let top: Vec<_> = a.children(Id::ROOT).map(|i| i.name.clone()).collect();
        assert_eq!(top.len(), 2, "{top:?}");
        assert_eq!(a.below(Id::ROOT).len(), 5);
    }
}
