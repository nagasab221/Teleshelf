//! What's on the shelf without being a file of the person's: small versions
//! of videos, the picture behind the window, albums. It travels like
//! everything else, sealed, but lies outside of all folders.
//!
//! Each of the three places is flat, and names say what belongs to what. What
//! belongs to nothing any more is cleared away while keeping house, so nobody
//! who deletes a file has to think of it.

use super::*;
use crate::media;

/// A video that should get a small version.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Wish {
    id: Id,
    sid: Id,
    /// Where the video is, if it isn't in the cache.
    path: Option<PathBuf>,
}

const FACE: &str = "your-picture.jpg";

/// The name of what goes with one version of a file.
fn small_name(id: Id, sid: Id) -> String {
    format!("{}-{}.mp4", id.hex(), sid.hex())
}

/// Two ids with a dash between, and perhaps an ending.
fn pair(name: &str) -> Option<(Id, Id)> {
    let (a, b) = name.split_once('-')?;
    Some((Id::from_hex(a)?, Id::from_hex(b.split('.').next()?)?))
}

/// Videos that load faster than they play on most lines don't need one.
fn worth_it(name: &str, c: &Content) -> bool {
    media::kind(name) == media::Kind::Video && c.facts.length > 0 && c.size > 12_000_000 && c.size * 8 / (c.facts.length as u64).div_ceil(1000) > 3_500_000
}

#[derive(Clone, Debug, PartialEq)]
pub struct Album {
    pub id: Id,
    pub name: String,
    /// The newest first.
    pub files: Vec<Id>,
}

impl Engine {
    // ---- small versions of videos ----

    /// The small version of a video as it is now, if there's one to be had.
    pub fn small_of(&self, id: Id) -> Option<Id> {
        let st = self.st.lock();
        let c = st.index.get(id)?.content.as_ref()?;
        let s = st.index.child(Id::OWN, &small_name(id, c.sid))?;
        (s.is_up() || st.here.get(&s.id).is_some_and(|h| h.pending.is_some())).then_some(s.id)
    }

    /// If this is a small version: the name of the video it's of.
    pub(super) fn small_name_of(ix: &Index, i: &Item) -> Option<String> {
        if i.parent != Id::OWN {
            return None;
        }
        Some(match pair(&i.name).and_then(|(id, _)| ix.get(id)) {
            Some(v) => format!("{}, small version", v.name),
            None if i.name.starts_with("your-picture") => "Your picture".into(),
            None => "Background".into(),
        })
    }

    /// Makes a small version when there's time, if the video is worth one.
    pub(super) fn offer_small(&self, id: Id, path: Option<PathBuf>) {
        if !self.limits.lock().small {
            return;
        }
        let st = self.st.lock();
        let Some((name, c)) = st.index.get(id).and_then(|i| Some((i.name.clone(), i.content.clone()?))) else { return };
        if !c.is_up() || !worth_it(&name, &c) || st.index.child(Id::OWN, &small_name(id, c.sid)).is_some() {
            return;
        }
        if st.index.meta::<Vec<Id>>("small_no").unwrap_or_default().contains(&c.sid) {
            return;
        }
        let mut l: Vec<Wish> = st.index.meta("to_small").unwrap_or_default();
        l.retain(|w| w.id != id);
        l.push(Wish { id, sid: c.sid, path });
        st.index.set_meta("to_small", &l);
        drop(st);
        self.go_small.notify_one();
    }

    /// Videos that wait for a small version.
    pub fn small_left(&self) -> usize {
        self.st.lock().index.meta::<Vec<Wish>>("to_small").map_or(0, |l| l.len())
    }

    pub(super) async fn run_small(self: Arc<Self>) {
        let mut ready = self.ready.subscribe();
        if ready.wait_for(|r| *r).await.is_err() {
            return;
        }
        loop {
            // Those that came here since, by being watched or kept.
            let e = self.clone();
            let _ = tokio::task::spawn_blocking(move || e.look_for_large()).await;
            while let Some(w) = self.look(|ix| ix.meta::<Vec<Wish>>("to_small").and_then(|l| l.into_iter().next())) {
                while self.paused.load(Relaxed) || !self.limits.lock().small {
                    tokio::time::sleep(Duration::from_secs(5)).await;
                }
                let made = self.make_small(&w).await;
                let st = self.st.lock();
                let mut l: Vec<Wish> = st.index.meta("to_small").unwrap_or_default();
                l.retain(|x| (x.id, x.sid) != (w.id, w.sid));
                st.index.set_meta("to_small", &l);
                if made == Some(false) {
                    // It won't work the next time either.
                    let mut no: Vec<Id> = st.index.meta("small_no").unwrap_or_default();
                    no.push(w.sid);
                    st.index.set_meta("small_no", &no);
                }
                drop(st);
                self.tell();
            }
            let _ = tokio::time::timeout(Duration::from_secs(180), self.go_small.notified()).await;
        }
    }

    fn look_for_large(&self) {
        let l: Vec<(Id, Id, u64)> = self.look(|ix| {
            let up = ix.all().filter(|i| i.is_up() && i.trashed == 0);
            up.filter_map(|i| i.content.as_ref().filter(|c| worth_it(&i.name, c) && ix.child(Id::OWN, &small_name(i.id, c.sid)).is_none()).map(|c| (i.id, c.sid, c.size))).collect()
        });
        for (id, sid, size) in l {
            if self.cache.peek(sid, size).is_some_and(|b| b.is_whole()) {
                self.offer_small(id, None);
            }
        }
    }

    /// `None` if the video can't be read right now.
    async fn make_small(&self, w: &Wish) -> Option<bool> {
        let c = self.look(|ix| ix.get(w.id).and_then(|i| i.content.clone())).filter(|c| c.sid == w.sid)?;
        // Holding on to it keeps it in the cache for so long.
        let blob = self.cache.peek(c.sid, c.size).filter(|b| b.is_whole());
        let from = match (&blob, &w.path) {
            (Some(b), _) => b.path().to_path_buf(),
            (None, Some(p)) if std::fs::metadata(p).is_ok_and(|m| m.len() == c.size) => p.clone(),
            _ => self.origin(&c)?,
        };
        let to = self.dir.join("work").join(format!("{}.mp4", Id::new().hex()));
        let done = media::small(&from, &to).await;
        let size = std::fs::metadata(&to).map_or(0, |m| m.len());
        if !done || size == 0 || size > c.size / 2 {
            let _ = std::fs::remove_file(&to);
            return Some(false);
        }
        Some(self.add_own(&small_name(w.id, w.sid), &to).is_some())
    }

    /// Puts a finished file, which is moved, among our own.
    pub(super) fn add_own(&self, name: &str, file: &Path) -> Option<Id> {
        let content = Content::new(std::fs::metadata(file).ok()?.len(), self.part_blocks);
        self.cache.adopt(content.sid, file).ok()?;
        let mut c = self.change();
        let i = c.st.index.new_item(Id::OWN, name, Some(content.clone()));
        let id = c.st.index.put(i, false);
        c.st.set_here(id, |h| h.pending = Some(Pending { content, source: Source::Cache, going: None, queued: now(), paused: false, failed: None, from: 0 }));
        drop(c);
        self.go_up.notify_waiters();
        self.go_up.notify_one();
        Some(id)
    }

    // ---- pictures of the person's own ----

    /// Keeps a picture (its bytes) as the background, in place of the last one.
    pub fn set_background(&self, picture: Option<&[u8]>) -> Option<Id> {
        self.set_picture("background.jpg", picture)
    }
    pub fn background(&self) -> Option<Id> {
        self.pictures("background.jpg").into_iter().next()
    }
    /// The same for the one that stands for the person.
    pub fn set_face(&self, picture: Option<&[u8]>) -> Option<Id> {
        self.set_picture(FACE, picture)
    }
    pub fn face(&self) -> Option<Id> {
        self.pictures(FACE).into_iter().next()
    }

    fn set_picture(&self, name: &str, picture: Option<&[u8]>) -> Option<Id> {
        let old = self.pictures(name);
        let Some(b) = picture else {
            self.purge(&old);
            return None;
        };
        let to = self.dir.join("work").join(Id::new().hex());
        std::fs::write(&to, b).ok()?;
        self.purge(&old);
        self.add_own(name, &to)
    }
    /// The newest first. Two computers may each have added one.
    fn pictures(&self, name: &str) -> Vec<Id> {
        let stem = name.split('.').next().unwrap_or(name);
        let mut l: Vec<(i64, Id)> = self.look(|ix| ix.children(Id::OWN).filter(|i| i.name.starts_with(stem)).map(|i| (i.added, i.id)).collect());
        l.sort_by_key(|x| -x.0);
        l.into_iter().map(|x| x.1).collect()
    }

    // ---- albums ----

    pub fn albums(&self) -> Vec<Album> {
        self.look(|ix| {
            let mut files: HashMap<Id, Vec<(i64, Id)>> = HashMap::new();
            for m in ix.children(Id::MEMBERS) {
                if let Some((album, file)) = pair(&m.name)
                    && ix.get(file).is_some()
                    && !ix.in_trash(file)
                {
                    files.entry(album).or_default().push((ix.get(file).map_or(0, |i| i.modified), file));
                }
            }
            let mut l: Vec<Album> = ix
                .children(Id::ALBUMS)
                .map(|a| {
                    let mut f = files.remove(&a.id).unwrap_or_default();
                    f.sort_unstable_by(|a, b| b.cmp(a));
                    f.dedup();
                    Album { id: a.id, name: a.name.clone(), files: f.into_iter().map(|f| f.1).collect() }
                })
                .collect();
            l.sort_by_key(|a| a.name.to_lowercase());
            l
        })
    }

    pub fn new_album(&self, name: &str) -> Option<Id> {
        self.new_folder(Id::ALBUMS, name)
    }

    pub fn add_to_album(&self, album: Id, files: &[Id]) {
        let mut c = self.change();
        let ix = &mut c.st.index;
        if ix.get(album).is_none() {
            return;
        }
        ix.together(|ix| {
            for f in files {
                let name = format!("{}-{}", album.hex(), f.hex());
                if ix.get(*f).is_some_and(|i| !i.is_dir()) && ix.child(Id::MEMBERS, &name).is_none() {
                    let i = ix.new_item(Id::MEMBERS, &name, None);
                    ix.put(i, true);
                }
            }
        });
    }

    pub fn take_from_album(&self, album: Id, files: &[Id]) {
        let l: Vec<Id> = self.look(|ix| ix.children(Id::MEMBERS).filter(|m| pair(&m.name).is_some_and(|(a, f)| a == album && files.contains(&f))).map(|m| m.id).collect());
        self.purge(&l);
    }

    /// The files in it stay where they are.
    pub fn delete_album(&self, album: Id) {
        self.purge(&[album]);
        self.clear_own();
    }

    /// Clears away what belongs to nothing any more.
    pub(super) fn clear_own(&self) {
        if !self.is_ready() {
            return;
        }
        let gone: Vec<Id> = self.look(|ix| {
            let small = ix.children(Id::OWN).filter(|i| pair(&i.name).is_some_and(|(id, sid)| ix.get(id).and_then(|v| v.content.as_ref()).is_none_or(|c| c.sid != sid)));
            let members = ix.children(Id::MEMBERS).filter(|m| pair(&m.name).is_none_or(|(a, f)| ix.get(a).is_none() || ix.get(f).is_none()));
            small.chain(members).map(|i| i.id).collect()
        });
        if !gone.is_empty() {
            self.purge(&gone);
        }
    }

    // ---- the same file more than once ----

    /// Files that hold exactly the same, the one that was added first in
    /// front. Known from the checksums: nothing is loaded.
    pub fn twins(&self) -> Vec<Vec<Id>> {
        self.look(|ix| {
            let mut by: HashMap<(u64, Vec<[u8; 32]>), Vec<(i64, Id)>> = HashMap::new();
            for i in ix.all().filter(|i| i.trashed == 0 && !ix.in_trash(i.id)) {
                if let Some(c) = i.content.as_ref().filter(|c| c.is_up() && c.size > 0 && c.is_sealed()) {
                    by.entry((c.size, c.parts.iter().map(|p| p.hash).collect())).or_default().push((i.added, i.id));
                }
            }
            let mut l: Vec<(u64, Vec<(i64, Id)>)> = by.into_iter().filter(|b| b.1.len() > 1).map(|(k, v)| (k.0 * (v.len() as u64 - 1), v)).collect();
            // Where there's most to win first.
            l.sort_unstable_by(|a, b| b.cmp(a));
            l.into_iter()
                .map(|(_, mut v)| {
                    v.sort_unstable();
                    v.into_iter().map(|x| x.1).collect()
                })
                .collect()
        })
    }
}
