//! The copy of the list in the channel: publishing it, taking in newer ones,
//! and putting everything back on an empty computer.

use super::*;
use crate::crypto::{self, BLOCK, BLOCK_PLAIN};
use crate::model::{Caption, Label, ListLabel, Part};
use crate::tg::{Error, Message, Patience};

/// How far putting a shelf back has come, for the setup page.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Restore {
    pub connected: bool,
    /// The date of the list that was found.
    pub list: Option<i64>,
    /// Looking through the channel message by message.
    pub looked: u32,
    pub of: u32,
    pub files: u32,
    pub finished: bool,
    pub problem: Option<String>,
}

/// Whether a recovery key belongs to what's in a channel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fit {
    Yes,
    No,
    /// There's no shelf in the channel.
    Nothing,
}

/// Looks at the pinned list, or for want of one at the latest files.
pub async fn fits(remote: &Remote, key: &crypto::RecoveryKey) -> Result<Fit, Error> {
    let p = Patience::For(Duration::from_secs(40));
    let k = key.label_key();
    let ours = |m: &Message| m.doc.is_some() && Caption::read(&k, &m.text).is_some();
    if let Some(m) = remote.pinned(p).await?
        && ours(&m)
    {
        return Ok(Fit::Yes);
    }
    let mut to = remote.newest().await?;
    let mut any = false;
    for _ in 0..20 {
        if to < 1 {
            break;
        }
        let ids: Vec<i32> = ((to - 99).max(1)..=to).collect();
        for m in remote.messages(&ids, p).await? {
            if ours(&m) {
                return Ok(Fit::Yes);
            }
            any |= m.doc.as_ref().is_some_and(|d| d.name.ends_with(".shelf"));
        }
        to -= 100;
    }
    Ok(if any { Fit::No } else { Fit::Nothing })
}

/// The folder in the labels of Teleshelf's own things.
pub(super) const OWN_PATH: &str = ".teleshelf-own";

/// How often to look whether another computer changed something.
const NEWS: Duration = Duration::from_secs(300);
/// After a change, wait this long for more.
const QUIET: Duration = Duration::from_secs(12);
/// But not longer than this.
const LATEST: Duration = Duration::from_secs(180);

impl Engine {
    pub fn restore_state(&self) -> Option<Restore> {
        self.restore.lock().clone()
    }
    fn restoring(&self, f: impl FnOnce(&mut Restore)) {
        f(self.restore.lock().get_or_insert_default());
        self.tell();
    }
    pub fn is_ready(&self) -> bool {
        *self.ready.borrow()
    }

    pub fn unpublished(&self) -> bool {
        let st = self.st.lock();
        st.index.shared_changes != st.published
    }

    pub(super) async fn run_lists(self: Arc<Self>) {
        // First of all: connect, and see what others did.
        loop {
            match self.catch_up().await {
                Ok(()) => break,
                Err(e) => {
                    let why = explain(&e);
                    self.restoring(|r| r.problem = Some(why));
                    // The window shows what's wrong; perhaps it gets put right.
                    tokio::time::sleep(Duration::from_secs(20)).await;
                }
            }
        }
        self.restoring(|r| {
            r.problem = None;
            r.finished = true
        });
        self.ready.send_replace(true);
        self.go_up.notify_waiters();
        self.tell();
        let mut pause = Duration::from_secs(10);
        let mut looked = Instant::now();
        loop {
            // Another computer may have the same shelf open.
            if looked.elapsed() > NEWS {
                looked = Instant::now();
                if let Err(e) = self.look_for_news().await {
                    eprintln!("teleshelf: couldn't look for changes: {e}");
                }
            }
            let (due, litter) = {
                let st = self.st.lock();
                let first = st.first_change.map_or(Duration::ZERO, |f| f.elapsed());
                let changed = st.index.shared_changes != st.published;
                (changed && (st.last_change.elapsed() >= QUIET || first >= LATEST), !changed && !st.litter.is_empty())
            };
            if due || litter {
                let began = Instant::now();
                let r = if due { self.publish().await } else { self.sweep().await };
                if let Err(e) = r {
                    eprintln!("teleshelf: the list couldn't be sent: {e}");
                    tokio::time::sleep(Duration::from_secs(30)).await;
                }
                // Large lists take a while; don't spend the line on them.
                pause = (began.elapsed() * 10).clamp(Duration::from_secs(5), Duration::from_secs(900));
            }
            let _ = tokio::time::timeout(Duration::from_secs(4), self.go_list.notified()).await;
            tokio::time::sleep(if due { pause } else { Duration::from_millis(500) }).await;
        }
    }

    pub(super) async fn look_for_news(&self) -> Result<(), Error> {
        if let Some(m) = self.remote.pinned(Patience::For(Duration::from_secs(30))).await?
            && !self.st.lock().lists.contains(&m.id)
        {
            self.take_list(&m).await?;
        }
        Ok(())
    }

    async fn catch_up(&self) -> Result<(), Error> {
        self.remote.connect(self.channel, Patience::Endless).await?;
        self.joined.send_replace(true);
        self.restoring(|r| {
            r.connected = true;
            r.problem = None
        });
        let (ours, empty) = {
            let st = self.st.lock();
            (st.lists.clone(), st.index.every().next().is_none())
        };
        let pinned = self.remote.pinned(Patience::Endless).await?;
        match pinned {
            Some(m) if ours.contains(&m.id) => Ok(()),
            Some(m) => match self.take_list(&m).await? {
                Some(l) => {
                    self.restoring(|r| r.list = Some(l.made));
                    // Then whatever came after it.
                    self.scan(l.upto + 1).await
                }
                None => self.scan(1).await,
            },
            None if empty || !ours.is_empty() => self.scan(1).await,
            None => Ok(()),
        }
    }

    /// Reads a list from the channel and takes in what's newer. `None` if it
    /// isn't one of ours.
    async fn take_list(&self, m: &Message) -> Result<Option<ListLabel>, Error> {
        let Some(Caption::List(l)) = Caption::read(&self.label_key, &m.text) else { return Ok(None) };
        let Some(doc) = &m.doc else { return Ok(None) };
        let mut bytes = vec![];
        for b in 0..doc.size.div_ceil(BLOCK as u64) {
            let len = (doc.size - b * BLOCK as u64).min(BLOCK as u64) as usize;
            let sealed = self.remote.read(m.id, b * BLOCK as u64, len, Patience::Endless).await?;
            let Ok(p) = crypto::open_block(&self.list_key, &l.sid.0, b, &sealed) else { return Ok(None) };
            bytes.extend(p);
        }
        let Some(list) = Index::read_list(&bytes) else { return Ok(None) };
        let mut c = self.change();
        let st = &mut *c.st;
        let litter = st.index.merge(list);
        st.add_litter(litter);
        if !st.lists.contains(&m.id) {
            st.lists.push(m.id);
            st.index.set_meta("lists", &st.lists);
        }
        // Files that were deleted elsewhere have nothing left to send.
        let gone: Vec<Id> = st.here.keys().filter(|id| st.index.get(**id).is_none()).copied().collect();
        for id in gone {
            if let Some(p) = st.here.remove(&id).and_then(|h| h.pending) {
                st.add_litter(p.content.parts.iter().map(|p| p.msg));
                self.forget_content(&p.content);
            }
            st.index.set_here::<Here>(id, None);
        }
        Ok(Some(l))
    }

    /// Goes through the channel from message `from` on, and puts back what
    /// the labels tell of.
    async fn scan(&self, from: i32) -> Result<(), Error> {
        let top = self.remote.newest().await?;
        let of = (top - from + 1).max(0) as u32;
        self.restoring(|r| r.of = of);
        let mut parts: HashMap<(Id, Id), Vec<(Label, i32, u64)>> = HashMap::new();
        let mut lists: Vec<(ListLabel, Message)> = vec![];
        let ids: Vec<i32> = (from..=top).collect();
        for (n, ids) in ids.chunks(100).enumerate() {
            for m in self.remote.messages(ids, Patience::Endless).await? {
                let Some(doc) = &m.doc else { continue };
                match Caption::read(&self.label_key, &m.text) {
                    Some(Caption::File(mut l)) => {
                        // Too long for the caption: all of it is in the part.
                        if l.cut
                            && l.part == 0
                            && let Ok(t) = self.remote.read(m.id, doc.size - crate::model::TRAILER as u64, crate::model::TRAILER, Patience::Endless).await
                            && let Some(full) = Label::from_trailer(&self.label_key, &t)
                        {
                            l = full;
                        }
                        parts.entry((l.id, l.sid)).or_default().push((l, m.id, doc.size));
                    }
                    Some(Caption::List(l)) => lists.push((l, m)),
                    None => {}
                }
            }
            let files = parts.len() as u32;
            self.restoring(|r| {
                r.looked = ((n as u32 + 1) * 100).min(of);
                r.files = files;
            });
        }
        // A list that isn't pinned any more is as good.
        lists.sort_by_key(|l| l.0.made);
        let known = self.st.lock().lists.clone();
        let mut upto = 0;
        for (l, m) in lists.iter().rev() {
            if known.contains(&m.id) {
                continue;
            }
            if self.take_list(m).await?.is_some() {
                self.restoring(|r| r.list = Some(l.made));
                upto = l.upto;
                break;
            }
        }
        let mut whole: Vec<Vec<(Label, i32, u64)>> = parts
            .into_values()
            .filter_map(|mut p| {
                p.sort_by_key(|x| (x.0.part, x.1));
                p.dedup_by_key(|x| x.0.part);
                let l = &p[0].0;
                let want = Content { size: l.size, part_blocks: l.part_blocks, ..Content::new(0, 1) }.part_count();
                // Before the list and not in it: deleted. After: new.
                (p.len() as u32 == want && p.iter().any(|x| x.1 > upto)).then_some(p)
            })
            .collect();
        whole.sort_by_key(|p| p[0].0.made);
        let mut c = self.change();
        c.st.index.together(|ix| {
            for p in whole {
                let l = p[0].0.clone();
                let parts = p.iter().map(|(l, msg, bytes)| Part { msg: *msg, bytes: *bytes, hash: l.hash }).collect();
                let content = Content { sid: l.sid, made: l.made, size: l.size, key: crypto::Key(l.key), part_blocks: l.part_blocks, parts, preview: l.preview, facts: l.facts };
                match ix.raw(l.id) {
                    // Deleted, or known with this content or a newer one.
                    Some(i) if i.dead || i.content.as_ref().is_some_and(|c| c.is_up() && c.made >= l.made) => {}
                    Some(_) => {
                        ix.edit(l.id, true, |i| i.content = Some(content));
                    }
                    None => {
                        let (folder, name) = l.path.rsplit_once('/').unwrap_or(("", &l.path));
                        let folder = if l.cut { format!("Recovered/{folder}") } else { folder.to_string() };
                        let folder = if folder == OWN_PATH { Id::OWN } else { ix.folders(Id::ROOT, &folder) };
                        let mut i = ix.new_item(folder, name, Some(content));
                        i.id = l.id;
                        i.modified = l.modified;
                        i.added = l.added;
                        ix.put(i, true);
                    }
                }
            }
        });
        Ok(())
    }

    /// Sends the list to the channel, pins it, and cleans up what no list
    /// speaks of any more.
    pub(super) async fn publish(&self) -> Result<(), Error> {
        // Another computer may have been faster.
        if let Some(m) = self.remote.pinned(Patience::Endless).await?
            && !self.st.lock().lists.contains(&m.id)
            && let Some(l) = self.take_list(&m).await?
        {
            self.scan(l.upto + 1).await?;
        }
        let (bytes, count, litter, label) = {
            let st = self.st.lock();
            let upto = st.here.values().filter_map(|h| h.pending.as_ref()).filter(|p| p.from > 0).map(|p| p.from).fold(self.top(), i32::min);
            let bytes = st.index.list();
            let items = st.index.all().filter(|i| !i.is_dir()).count() as u32;
            (bytes, st.index.shared_changes, st.litter.clone(), ListLabel { sid: Id::new(), made: now(), device: self.device, upto, items })
        };
        let up = Upload { file: i64::from_le_bytes(crypto::random()), bytes: bytes.chunks(BLOCK_PLAIN).map(|c| crypto::sealed_len(c.len() as u64)).sum() };
        for (n, c) in bytes.chunks(BLOCK_PLAIN).enumerate() {
            let sealed = crypto::seal_block(&self.list_key, &label.sid.0, n as u64, c);
            let len = sealed.len();
            self.remote.upload_block(&up, n as i32, sealed).await?;
            self.up.add(len);
        }
        let name = format!("{:016x}.shelf", up.file as u64);
        let m = self.remote.send(&up, &name, &Caption::List(label).text(&self.label_key), i64::from_le_bytes(crypto::random())).await?;
        let old = {
            let mut st = self.st.lock();
            st.lists.push(m.id);
            st.index.set_meta("lists", &st.lists);
            // One spare, should the newest turn out broken.
            let n = st.lists.len().saturating_sub(2);
            st.lists[..n].to_vec()
        };
        self.remote.pin(m.id, true).await?;
        {
            let mut st = self.st.lock();
            st.published = count;
            let all = st.index.shared_changes == count;
            st.first_change = if all { None } else { Some(Instant::now()) };
            st.index.set_meta("unpublished", &!all);
        }
        if !old.is_empty() {
            self.remote.delete(&old).await?;
            let mut st = self.st.lock();
            st.lists.retain(|l| !old.contains(l));
            st.index.set_meta("lists", &st.lists);
        }
        self.sweep_these(litter).await?;
        self.tell();
        Ok(())
    }

    /// Deletes messages nobody needs. Only when the list is up to date.
    async fn sweep(&self) -> Result<(), Error> {
        let litter = self.st.lock().litter.clone();
        self.sweep_these(litter).await
    }

    async fn sweep_these(&self, litter: Vec<i32>) -> Result<(), Error> {
        // Better to leave one too many than to delete one that's needed.
        let used: std::collections::HashSet<i32> = {
            let st = self.st.lock();
            let up = st.index.every().filter_map(|i| i.content.as_ref()).flat_map(|c| c.parts.iter().map(|p| p.msg));
            let going = st.here.values().filter_map(|h| h.pending.as_ref()).flat_map(|p| p.content.parts.iter().map(|p| p.msg));
            up.chain(going).collect()
        };
        let mut ids: Vec<i32> = litter.iter().filter(|m| !used.contains(m)).copied().collect();
        ids.sort();
        ids.dedup();
        for some in ids.chunks(100) {
            self.remote.delete(some).await?;
        }
        let mut st = self.st.lock();
        st.litter.retain(|m| !litter.contains(m));
        st.index.set_meta("litter", &st.litter);
        Ok(())
    }

    /// Looks whether every part of every file is still in the channel.
    /// Returns the files that are missing something.
    pub async fn verify(&self, progress: impl Fn(usize, usize)) -> Result<Vec<Id>, Error> {
        let all: Vec<(i32, u64, Id)> = self.look(|ix| ix.all().filter(|i| i.is_up()).flat_map(|i| i.content.iter().flat_map(|c| c.parts.iter().map(|p| (p.msg, p.bytes, i.id)))).collect());
        let mut bad = vec![];
        for (n, some) in all.chunks(100).enumerate() {
            let ids: Vec<i32> = some.iter().map(|s| s.0).collect();
            let there: HashMap<i32, u64> = self.remote.messages(&ids, Patience::For(Duration::from_secs(60))).await?.into_iter().filter_map(|m| Some((m.id, m.doc?.size))).collect();
            bad.extend(some.iter().filter(|s| there.get(&s.0) != Some(&s.1)).map(|s| s.2));
            progress((n + 1) * 100, all.len());
        }
        bad.dedup();
        Ok(bad)
    }
}

impl Engine {
    /// Sends the list right now.
    pub async fn publish_now(&self) -> Result<(), Error> {
        self.publish().await
    }
    /// The messages that hold copies of the list.
    pub fn list_messages(&self) -> Vec<i32> {
        self.st.lock().lists.clone()
    }
}
