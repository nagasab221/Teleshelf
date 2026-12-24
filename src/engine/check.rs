//! Whether the files in a folder of this computer are really on the shelf,
//! so that they could be deleted here.
//!
//! That needs next to no loading: what's in the channel was sealed from bytes
//! whose checksum is in the list. So the files here are compared with those
//! checksums, Telegram is asked whether every part is there in full, and a
//! few pieces picked at random are loaded to see that they open.

use super::*;
use crate::crypto::BLOCK_PLAIN;
use crate::tg::Patience;
use std::os::unix::fs::FileExt;
use tokio::task::JoinSet;

/// Pieces that are loaded, of half a megabyte each.
const SAMPLE: usize = 40;

#[derive(Clone, Debug, PartialEq)]
pub struct Found {
    pub path: PathBuf,
    pub size: u64,
    pub id: Id,
    stamp: Stamp,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Step {
    #[default]
    Looking,
    /// Bytes read here, of so many.
    Comparing(u64, u64),
    /// Parts asked for, of so many.
    Asking(usize, usize),
    /// Pieces loaded, of so many.
    Loading(usize, usize),
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Checked {
    /// These are on the shelf, byte for byte.
    pub safe: Vec<Found>,
    /// These aren't, or not as they are here.
    pub missing: Vec<(PathBuf, u64)>,
    /// These should be, but something is wrong.
    pub broken: Vec<(PathBuf, u64)>,
    /// Bytes that were loaded.
    pub loaded: u64,
}

/// The checksums of a file, part by part.
fn hashes(path: &Path, part: u64, read: &AtomicU64, stop: &AtomicBool) -> std::io::Result<Vec<[u8; 32]>> {
    let f = std::fs::File::open(path)?;
    let size = f.metadata()?.len();
    let mut out = vec![];
    let mut buf = vec![0; 1 << 20];
    let mut at = 0;
    loop {
        let end = (at + part).min(size);
        let mut h = blake3::Hasher::new();
        while at < end {
            if stop.load(Relaxed) {
                return Err(std::io::ErrorKind::Interrupted.into());
            }
            let n = ((end - at) as usize).min(buf.len());
            f.read_exact_at(&mut buf[..n], at)?;
            h.update(&buf[..n]);
            read.fetch_add(n as u64, Relaxed);
            at += n as u64;
        }
        out.push(h.finalize().into());
        if at >= size {
            return Ok(out);
        }
    }
}

fn walk(dir: &Path, skip: &[PathBuf], out: &mut Vec<(PathBuf, Stamp)>) {
    let Ok(l) = std::fs::read_dir(dir) else { return };
    let mut l: Vec<_> = l.flatten().collect();
    l.sort_by_key(|e| e.file_name());
    for f in l {
        let (Ok(kind), path) = (f.file_type(), f.path()) else { continue };
        if kind.is_dir() && !skip.contains(&path) {
            walk(&path, skip, out);
        } else if kind.is_file()
            && let Ok(m) = f.metadata()
        {
            out.push((path, Stamp::of(&m)));
        }
    }
}

/// Ends the reading when whoever wanted it is gone.
struct Stopper(Arc<AtomicBool>);
impl Drop for Stopper {
    fn drop(&mut self) {
        self.0.store(true, Relaxed);
    }
}

impl Engine {
    /// Dropping this stops it.
    pub async fn check_folder(self: Arc<Self>, folder: PathBuf, say: impl Fn(Step)) -> Result<Checked, String> {
        say(Step::Looking);
        if backup::shown().iter().any(|m| folder.starts_with(m) || m.starts_with(&folder)) || folder.starts_with(&self.dir) {
            return Err("That's the shelf itself. Choose a folder with the originals.".into());
        }
        let (dir, own) = (folder.clone(), self.dir.clone());
        let files = tokio::task::spawn_blocking(move || {
            let mut v = vec![];
            walk(&dir, &[own], &mut v);
            v
        })
        .await
        .map_err(|e| e.to_string())?;

        // By size first: that alone rules most out.
        let mut by_size: HashMap<u64, Vec<(Id, Content)>> = HashMap::new();
        self.look(|ix| {
            for i in ix.all().filter(|i| i.is_up() && i.trashed == 0 && !ix.in_trash(i.id)) {
                if let Some(c) = &i.content {
                    by_size.entry(c.size).or_default().push((i.id, c.clone()));
                }
            }
        });
        let mut r = Checked::default();
        let mut maybe = vec![];
        for (path, stamp) in files {
            match by_size.get(&stamp.size) {
                Some(l) => maybe.push((path, stamp, l.clone())),
                None => r.missing.push((path, stamp.size)),
            }
        }
        let all: u64 = maybe.iter().map(|m| m.1.size).sum();
        let (read, stop) = (Arc::new(AtomicU64::new(0)), Arc::new(AtomicBool::new(false)));
        let _stopper = Stopper(stop.clone());
        let mut same: Vec<(Found, Content)> = vec![];
        let mut set = JoinSet::new();
        let mut left = maybe.into_iter();
        loop {
            while set.len() < 3
                && let Some((path, stamp, l)) = left.next()
            {
                let (read, stop) = (read.clone(), stop.clone());
                set.spawn_blocking(move || {
                    let mut hit = None;
                    let mut known: Option<(u64, Vec<[u8; 32]>)> = None;
                    for (id, c) in l {
                        if known.as_ref().is_none_or(|k| k.0 != c.part_plain()) {
                            known = hashes(&path, c.part_plain(), &read, &stop).ok().map(|h| (c.part_plain(), h));
                        }
                        if known.as_ref().is_some_and(|k| k.1.len() == c.parts.len() && k.1.iter().zip(&c.parts).all(|(a, b)| *a == b.hash)) {
                            hit = Some((id, c));
                            break;
                        }
                    }
                    // Not if it was written to meanwhile.
                    let still = std::fs::metadata(&path).is_ok_and(|m| Stamp::of(&m) == stamp);
                    (path, stamp, hit.filter(|_| still))
                });
            }
            say(Step::Comparing(read.load(Relaxed).min(all), all));
            match tokio::time::timeout(Duration::from_millis(200), set.join_next()).await {
                Err(_) => {}
                Ok(None) => break,
                Ok(Some(Ok((path, stamp, Some((id, c)))))) => same.push((Found { path, size: stamp.size, id, stamp }, c)),
                Ok(Some(Ok((path, stamp, None)))) => r.missing.push((path, stamp.size)),
                Ok(Some(Err(e))) => return Err(e.to_string()),
            }
        }

        // Is every part of them in the channel, in full?
        let mut ask: Vec<(i32, u64)> = same.iter().flat_map(|(_, c)| c.parts.iter().map(|p| (p.msg, p.bytes))).collect();
        ask.sort_unstable();
        ask.dedup();
        let mut lost = std::collections::HashSet::new();
        for (n, some) in ask.chunks(100).enumerate() {
            say(Step::Asking(n * 100, ask.len()));
            let ids: Vec<i32> = some.iter().map(|s| s.0).collect();
            let there = self.remote.messages(&ids, Patience::For(Duration::from_secs(60))).await.map_err(|e| explain(&e))?;
            let there: HashMap<i32, u64> = there.into_iter().filter_map(|m| Some((m.id, m.doc?.size))).collect();
            lost.extend(some.iter().filter(|s| there.get(&s.0) != Some(&s.1)).map(|s| s.0));
        }

        // Do they open? Large files get more of the samples than small ones.
        let ends: Vec<u64> = same.iter().scan(0, |n, (_, c)| Some({ *n += c.block_count(); *n })).collect();
        let blocks = ends.last().copied().unwrap_or(0);
        let mut picks: Vec<u64> = (0..if blocks > 0 { SAMPLE } else { 0 }).map(|_| u64::from_le_bytes(crate::crypto::random()) % blocks).collect();
        picks.sort_unstable();
        picks.dedup();
        let of = picks.len();
        let mut wrong = std::collections::HashSet::new();
        let mut set = JoinSet::new();
        let (mut picks, mut done) = (picks.into_iter(), 0);
        loop {
            while set.len() < 4
                && let Some(p) = picks.next()
            {
                let n = ends.partition_point(|e| *e <= p);
                let block = p - if n == 0 { 0 } else { ends[n - 1] };
                let (e, c, path) = (self.clone(), same[n].1.clone(), same[n].0.path.clone());
                set.spawn(async move {
                    let got = e.fetch(&c, block, Patience::For(Duration::from_secs(60))).await;
                    let mut here = vec![0; c.block_len(block)];
                    let ok = std::fs::File::open(path).and_then(|f| f.read_exact_at(&mut here, block * BLOCK_PLAIN as u64)).is_ok();
                    (n, here.len(), got.map(|g| ok && g == here))
                });
            }
            say(Step::Loading(done, of));
            let Some(x) = set.join_next().await else { break };
            done += 1;
            match x.map_err(|e| e.to_string())? {
                (n, len, Ok(ok)) => {
                    r.loaded += len as u64;
                    if !ok {
                        wrong.insert(n);
                    }
                }
                (_, _, Err(down::ReadError::Offline)) => return Err("There's no connection to Telegram right now. Try again later.".into()),
                (n, ..) => {
                    wrong.insert(n);
                }
            }
        }
        for (n, (f, c)) in same.into_iter().enumerate() {
            if wrong.contains(&n) || c.parts.iter().any(|p| lost.contains(&p.msg)) {
                r.broken.push((f.path, f.size));
            } else {
                // The original is at hand: a good moment for a small version.
                self.offer_small(f.id, Some(f.path.clone()));
                self.st.lock().set_origin(c.sid, &f.path, f.stamp);
                self.near.lock().insert(c.sid);
                r.safe.push(f);
            }
        }
        r.safe.sort_by(|a, b| a.path.cmp(&b.path));
        r.missing.sort();
        r.broken.sort();
        Ok(r)
    }

    /// Moves files that were found to be safe to this computer's trash, if
    /// they're still what they were. Returns how many, and what went wrong.
    pub fn trash_here(&self, files: &[Found]) -> (usize, Option<String>) {
        let (mut n, mut why) = (0, None);
        for f in files {
            let still = std::fs::metadata(&f.path).is_ok_and(|m| Stamp::of(&m) == f.stamp) && self.look(|ix| ix.get(f.id).is_some_and(|i| i.is_up()) && !ix.in_trash(f.id));
            if !still {
                why = Some("Some changed since they were checked, and were left alone.".into());
                continue;
            }
            match trash::delete(&f.path) {
                Ok(()) => {
                    n += 1;
                    if let Some(c) = self.content(f.id) {
                        self.near.lock().remove(&c.sid);
                    }
                }
                Err(e) => why = Some(format!("Some couldn't be moved: {e}")),
            }
        }
        (n, why)
    }
}
