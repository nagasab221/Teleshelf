//! Files that are in the channel without being on the shelf: somebody passed
//! them on from another chat. They can be put on the shelf where they lie,
//! without going up again. They aren't sealed, until that's asked for.

use super::*;
use crate::app::show;
use crate::model::{Caption, Facts};
use crate::tg::{Error, Message, Patience};
use std::collections::HashSet;

/// How often to look for them, and how often while someone's waiting.
const OFTEN: Duration = Duration::from_secs(45);
const WAITING: Duration = Duration::from_secs(3);

/// A file that could be put on the shelf.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Stray {
    pub msg: i32,
    pub name: String,
    pub size: u64,
    pub facts: Facts,
    /// When it was first sent.
    pub date: i64,
}

/// What it's called, for those that were sent without a name.
fn name(m: &Message, name: &str, mime: &str) -> String {
    if let Some(n) = clean_name(name) {
        return n;
    }
    let (kind, end) = mime.split_once('/').unwrap_or(("", ""));
    let what = match (kind, end) {
        ("image", _) => "Photo",
        ("video", _) => "Video",
        ("audio", "ogg") => "Voice message",
        ("audio", _) => "Sound",
        _ => "File",
    };
    let end = match end {
        "jpeg" => "jpg",
        "mpeg" if kind == "audio" => "mp3",
        "x-matroska" => "mkv",
        "quicktime" => "mov",
        "plain" => "txt",
        e if (2..=4).contains(&e.len()) && e.chars().all(|c| c.is_ascii_alphanumeric()) => e,
        _ => return format!("{what} {}", show::stamp(m.date)),
    };
    format!("{what} {}.{end}", show::stamp(m.date))
}

impl Engine {
    // ---- finding them ----

    /// Those that were found and neither taken nor left.
    pub fn strays(&self) -> Vec<Stray> {
        self.strays.lock().clone()
    }
    pub fn stray_count(&self) -> usize {
        self.strays.lock().len()
    }

    fn set_strays(&self, l: Vec<Stray>) {
        let mut now = self.strays.lock();
        if *now != l {
            self.look(|ix| ix.set_meta("strays", &l));
            *now = l;
            drop(now);
            self.tell();
        }
    }

    /// The messages files on the shelf are in.
    fn taken(ix: &Index) -> HashSet<i32> {
        ix.every().filter_map(|i| i.content.as_ref()).flat_map(|c| c.parts.iter().map(|p| p.msg)).collect()
    }

    /// Looks right away.
    pub fn look_for_strays(&self) {
        self.go_stray.notify_one();
    }
    /// Goes through the whole channel again, for those that were left there.
    pub fn look_for_all_strays(&self) {
        self.all_strays.store(true, Relaxed);
        self.go_stray.notify_one();
    }
    /// Whether that's still going on.
    pub fn looks_for_all(&self) -> bool {
        self.all_strays.load(Relaxed)
    }
    /// Looks more often for a while. To be said again and again.
    pub fn expect_strays(&self) {
        let was = self.expecting.lock().replace(Instant::now() + Duration::from_secs(5));
        if was.is_none_or(|w| w < Instant::now()) {
            self.look_for_strays();
        }
    }

    pub(super) async fn run_strays(self: Arc<Self>) {
        let mut ready = self.ready.subscribe();
        if ready.wait_for(|r| *r).await.is_err() {
            return;
        }
        *self.strays.lock() = self.look(|ix| ix.meta("strays")).unwrap_or_default();
        self.tell();
        loop {
            if let Err(e) = self.find_strays().await {
                eprintln!("teleshelf: couldn't look for new files in the channel: {e}");
            }
            let wait = if self.expecting.lock().is_some_and(|t| t > Instant::now()) { WAITING } else { OFTEN };
            let _ = tokio::time::timeout(wait, self.go_stray.notified()).await;
        }
    }

    /// Looks at what was posted since the last time. The first time that's
    /// everything.
    async fn find_strays(&self) -> Result<(), Error> {
        let all = self.looks_for_all();
        let mut upto: i32 = if all { 0 } else { self.look(|ix| ix.meta("strays_upto")).unwrap_or(0) };
        loop {
            let last = upto + 100;
            let ids: Vec<i32> = (upto + 1..=last).collect();
            let got = self.remote.messages(&ids, Patience::For(Duration::from_secs(60))).await?;
            // Others follow, so all of these are there by now.
            let more = last < self.top();
            let next = if more { last } else { got.iter().map(|m| m.id).max().unwrap_or(upto) };
            let mut l = self.strays();
            for m in &got {
                if let Some(d) = &m.doc
                    && !d.sticker
                    && d.size > 0
                    && !d.name.ends_with(".shelf")
                    && Caption::read(&self.label_key, &m.text).is_none()
                    && l.iter().all(|s| s.msg != m.id)
                {
                    l.push(Stray { msg: m.id, name: name(m, &d.name, &d.mime), size: d.size, facts: d.facts, date: m.date });
                }
            }
            // Another computer may have taken some.
            if !l.is_empty() {
                let used = self.look(Engine::taken);
                l.retain(|s| !used.contains(&s.msg));
            }
            // First these, or they'd be passed over for good.
            self.set_strays(l);
            if next != upto {
                self.look(|ix| ix.set_meta("strays_upto", &next));
                upto = next;
            }
            if !more {
                if all {
                    self.all_strays.store(false, Relaxed);
                    self.tell();
                }
                return Ok(());
            }
            tokio::time::sleep(self.remote.at_ease(Duration::from_millis(400))).await;
        }
    }

    /// Doesn't offer these any more. They stay in the channel.
    pub fn leave_strays(&self, msgs: &[i32]) {
        let mut l = self.strays();
        l.retain(|s| !msgs.contains(&s.msg));
        self.set_strays(l);
    }

    /// Puts these in a folder. Returns how many there were: some may have been
    /// deleted from the channel since.
    pub async fn take_strays(&self, msgs: &[i32], folder: Id) -> Result<usize, Error> {
        // They're not offered while this goes on. On the disk they are.
        let l: Vec<Stray> = self.strays.lock().extract_if(.., |s| msgs.contains(&s.msg)).collect();
        self.tell();
        let r = self.take_these(&l, folder).await;
        let mut now = self.strays.lock();
        if r.is_err() {
            now.extend(l);
            now.sort_by_key(|s| s.msg);
        }
        self.look(|ix| ix.set_meta("strays", &*now));
        drop(now);
        self.tell();
        r
    }

    async fn take_these(&self, l: &[Stray], folder: Id) -> Result<usize, Error> {
        let mut there = HashMap::new();
        for some in l.chunks(100) {
            let some: Vec<i32> = some.iter().map(|s| s.msg).collect();
            there.extend(self.remote.messages(&some, Patience::For(Duration::from_secs(30))).await?.into_iter().filter_map(|m| Some((m.id, m.doc?.size))));
        }
        let new: Vec<Id> = {
            let mut c = self.change();
            let folder = if c.st.index.is_dir(folder) { folder } else { Id::ROOT };
            let used = Engine::taken(&c.st.index);
            c.st.index.together(|ix| {
                l.iter()
                    .filter(|s| there.get(&s.msg) == Some(&s.size) && !used.contains(&s.msg))
                    .map(|s| {
                        let mut i = ix.new_item(folder, &s.name, Some(Content::plain(s.msg, s.size, s.facts)));
                        i.modified = s.date;
                        ix.put(i, true)
                    })
                    .collect()
            })
        };
        new.iter().for_each(|id| self.entry_changed(*id));
        Ok(new.len())
    }

    // ---- sealing them ----

    /// Whether any of these, or what's in them, could be sealed.
    pub fn can_seal(&self, ids: &[Id]) -> bool {
        self.look(|ix| {
            let going = self.sealing(ix);
            ids.iter().flat_map(|id| ix.below(*id)).any(|id| ix.get(id).is_some_and(Item::is_open) && !going.contains(&id))
        })
    }
    /// Whether a file lies in the channel as somebody else sent it.
    pub fn is_open(&self, id: Id) -> bool {
        self.look(|ix| ix.get(id).is_some_and(Item::is_open))
    }

    /// Those that are to be sealed, in order.
    pub(super) fn sealing(&self, ix: &Index) -> Vec<Id> {
        ix.meta("to_seal").unwrap_or_default()
    }

    /// Sends these again, sealed, one after the other: all that's in them, if
    /// they're folders. The open ones are deleted from the channel after that.
    pub fn seal(&self, ids: &[Id]) {
        let st = self.st.lock();
        let mut l = self.sealing(&st.index);
        for id in ids.iter().flat_map(|id| st.index.below(*id)) {
            if st.index.get(id).is_some_and(Item::is_open) && !l.contains(&id) {
                l.push(id);
            }
        }
        st.index.set_meta("to_seal", &l);
        drop(st);
        self.go_seal.notify_one();
        self.tell();
    }

    /// Leaves one as it is after all.
    pub fn dont_seal(&self, id: Id) {
        let st = self.st.lock();
        let mut l = self.sealing(&st.index);
        l.retain(|x| *x != id);
        st.index.set_meta("to_seal", &l);
        drop(st);
        self.tell();
    }

    pub(super) async fn run_seal(self: Arc<Self>) {
        let mut ready = self.ready.subscribe();
        if ready.wait_for(|r| *r).await.is_err() {
            return;
        }
        loop {
            let Some(id) = self.look(|ix| self.sealing(ix).first().copied()) else {
                self.go_seal.notified().await;
                continue;
            };
            match self.seal_one(id).await {
                Ok(()) => {}
                Err(ReadError::Offline) => {
                    tokio::time::sleep(Duration::from_secs(5)).await;
                    continue;
                }
                Err(e) => {
                    let name = self.look(|ix| ix.get(id).map(|i| i.name.clone())).unwrap_or_default();
                    self.say(format!("{name} couldn't be encrypted: {e}"));
                }
            }
            self.dont_seal(id);
        }
    }

    /// Whether it's still to be done.
    fn to_seal(&self, id: Id, sid: Id) -> bool {
        let st = self.st.lock();
        let same = st.index.get(id).is_some_and(|i| i.is_open() && i.content.as_ref().is_some_and(|c| c.sid == sid));
        same && !st.index.in_trash(id) && st.here.get(&id).is_none_or(|h| h.pending.is_none()) && self.sealing(&st.index).contains(&id)
    }

    async fn seal_one(&self, id: Id) -> Result<(), ReadError> {
        let Some(c) = self.look(|ix| ix.get(id).filter(|i| i.is_open()).and_then(|i| i.content.clone())) else { return Ok(()) };
        let disk = |e: std::io::Error| ReadError::Disk(super::up::plain(&e));
        // All of it here first.
        {
            let blob = self.cache.get(c.sid, c.size).map_err(disk)?;
            let need = c.size - blob.held().min(c.size);
            if free_at(&self.dir).is_some_and(|f| f < need + (1 << 30)) {
                return Err(ReadError::Disk("there isn't enough room on this computer's disk to fetch it".into()));
            }
            let (c, blob) = (&c, &*blob);
            down::each_block((0..c.block_count()).filter(|b| !blob.has(*b)), 6, |b| async move {
                while self.paused.load(Relaxed) {
                    tokio::time::sleep(Duration::from_millis(300)).await;
                }
                if self.to_seal(id, c.sid) {
                    self.need(c, blob, b, &self.slow, Patience::For(Duration::from_secs(120))).await?;
                    self.tell();
                }
                Ok(())
            })
            .await?;
            blob.save_map();
            if !blob.is_whole() || !self.to_seal(id, c.sid) {
                return Ok(());
            }
        }
        // Then it's like a file that was changed: the new content goes up, and
        // takes the place of the old one once it's there.
        let new = Content { facts: c.facts, ..Content::new(c.size, self.part_blocks) };
        let _ = std::fs::copy(self.thumb_path(c.sid), self.thumb_path(new.sid));
        self.cache.adopt(new.sid, &self.cache.path(c.sid)).map_err(disk)?;
        self.cache.remove(c.sid);
        self.st.lock().set_here(id, |h| h.pending = Some(Pending { content: new, source: Source::Cache, going: None, queued: now(), paused: false, failed: None, from: 0 }));
        self.go_up.notify_waiters();
        self.go_up.notify_one();
        self.tell();
        // One after the other, so that they don't all lie on this disk.
        while self.st.lock().here.get(&id).and_then(|h| h.pending.as_ref()).is_some_and(|p| p.failed.is_none() && !p.paused) {
            tokio::time::sleep(self.remote.at_ease(Duration::from_secs(1))).await;
        }
        Ok(())
    }
}
