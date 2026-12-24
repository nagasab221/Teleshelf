//! A second channel with a copy of everything, should the first one be lost.
//!
//! Telegram copies the messages by itself, so nothing goes up twice. The
//! spare gets a list of its own, which speaks of the messages there: it's a
//! whole shelf, and can be opened like one, with the same recovery key.

use super::*;
use crate::crypto::{self, BLOCK_PLAIN};
use crate::model::{Caption, ListLabel};
use crate::tg::{Error, Trouble};
use std::collections::HashSet;

/// Messages copied at once, and how long to wait after that. Telegram counts.
const SOME: usize = 50;
const BETWEEN: Duration = Duration::from_secs(4);
/// The list goes there at most this often.
const LISTS: Duration = Duration::from_secs(600);

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
struct Spare {
    channel: i64,
    title: String,
    /// Copies of the list there.
    lists: Vec<i32>,
    /// What the last one spoke of.
    print: [u8; 32],
    /// When everything was there last.
    whole: i64,
}

/// How the spare channel is doing.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SpareState {
    pub channel: i64,
    pub title: String,
    /// Parts that are there, of so many.
    pub there: usize,
    pub of: usize,
    /// When everything was there last, 0 for never.
    pub whole: i64,
    pub problem: Option<String>,
}

type Copies = HashMap<i32, i32>;

impl Engine {
    fn spare(&self) -> Option<Spare> {
        self.look(|ix| ix.meta::<Option<Spare>>("spare")).flatten()
    }
    pub(super) fn copies(&self) -> Copies {
        self.look(|ix| ix.meta::<Vec<(i32, i32)>>("spare_map")).unwrap_or_default().into_iter().collect()
    }
    pub(super) fn keep_copies(&self, m: &Copies) {
        self.look(|ix| ix.set_meta("spare_map", &m.iter().map(|(a, b)| (*a, *b)).collect::<Vec<_>>()));
    }
    /// Changes what's kept about the spare, unless it's another by now.
    fn with_spare(&self, channel: i64, f: impl FnOnce(&mut Spare)) {
        self.look(|ix| {
            if let Some(mut s) = ix.meta::<Option<Spare>>("spare").flatten().filter(|s| s.channel == channel) {
                f(&mut s);
                ix.set_meta("spare", &Some(s));
            }
        });
    }

    /// Copies everything to this channel from now on, or no longer.
    pub fn set_spare(&self, to: Option<(i64, String)>) {
        if self.spare().map(|s| s.channel) == to.as_ref().map(|t| t.0) {
            return;
        }
        self.look(|ix| {
            ix.set_meta("spare", &to.map(|(channel, title)| Spare { channel, title, ..Default::default() }));
            ix.set_meta("spare_map", &Vec::<(i32, i32)>::new());
        });
        *self.spare_problem.lock() = None;
        self.go_spare.notify_one();
        self.tell();
    }

    /// Its number and name, 0 for none.
    pub fn spare_channel(&self) -> (i64, String) {
        self.spare().map(|s| (s.channel, s.title)).unwrap_or_default()
    }

    pub fn spare_state(&self) -> Option<SpareState> {
        let s = self.spare()?;
        let copies = self.copies();
        let need = self.needed();
        Some(SpareState { channel: s.channel, title: s.title, there: need.iter().filter(|m| copies.contains_key(m)).count(), of: need.len(), whole: s.whole, problem: self.spare_problem.lock().clone() })
    }

    /// The messages that hold files, in order.
    fn needed(&self) -> Vec<i32> {
        let mut v: Vec<i32> = self.look(|ix| ix.every().filter(|i| i.is_up()).filter_map(|i| i.content.as_ref()).flat_map(|c| c.parts.iter().map(|p| p.msg)).filter(|m| *m > 0).collect());
        v.sort_unstable();
        v.dedup();
        v
    }

    pub(super) async fn run_spare(self: Arc<Self>) {
        let mut ready = self.ready.subscribe();
        if ready.wait_for(|r| *r).await.is_err() {
            return;
        }
        let (mut open, mut listed) = (0, None);
        loop {
            let mut wait = Duration::from_secs(20);
            if let Some(s) = self.spare()
                && !self.paused.load(Relaxed)
            {
                let r = async {
                    if open != s.channel {
                        self.remote.spare_open(s.channel).await?;
                        open = s.channel;
                        listed = None;
                    }
                    self.copy_more(&s, &mut listed).await
                }
                .await;
                *self.spare_problem.lock() = match r {
                    Ok(()) => None,
                    Err(e) => {
                        open = 0;
                        wait = Duration::from_secs(60);
                        Some(match e {
                            Error::Trouble(Trouble::NoChannel) => "The bot can't reach the spare channel. Check that it's still an admin there.".into(),
                            Error::Trouble(Trouble::NoRights) => "The bot may not do this in the spare channel. It needs to post, edit and delete messages.".into(),
                            e => explain(&e),
                        })
                    }
                };
                self.tell();
            }
            let _ = tokio::time::timeout(wait, self.go_spare.notified()).await;
        }
    }

    async fn copy_more(&self, s: &Spare, listed: &mut Option<Instant>) -> Result<(), Error> {
        let mut copies = self.copies();
        // Another computer may have copied some already.
        if let Some(m) = self.remote.spare_pinned().await?
            && !s.lists.contains(&m.id)
            && let Some((list, _)) = self.read_list_at(&m, true).await?
        {
            let ours: HashMap<(Id, Id), Vec<i32>> = self.look(|ix| ix.every().filter_map(|i| Some(((i.id, i.content.as_ref()?.sid), i.content.as_ref()?.parts.iter().map(|p| p.msg).collect()))).collect());
            for i in list {
                if let Some(c) = &i.content
                    && let Some(l) = ours.get(&(i.id, c.sid))
                {
                    l.iter().zip(&c.parts).for_each(|(a, b)| {
                        copies.entry(*a).or_insert(b.msg);
                    });
                }
            }
            self.keep_copies(&copies);
            self.with_spare(s.channel, |s| s.lists.push(m.id));
        }

        // Gone ones are the main channel's trouble, not to be stuck on.
        let mut gone: HashSet<i32> = HashSet::new();
        loop {
            let need = self.needed();
            let some: Vec<i32> = need.iter().filter(|m| !copies.contains_key(m) && !gone.contains(*m)).take(SOME).copied().collect();
            if some.is_empty() || self.paused.load(Relaxed) || self.spare().is_none_or(|n| n.channel != s.channel) {
                break;
            }
            let got = self.remote.spare_copy(&some).await?;
            gone.extend(some.iter().filter(|m| !got.iter().any(|g| g.0 == **m)));
            copies.extend(got);
            self.keep_copies(&copies);
            self.tell();
            if some.len() == SOME {
                tokio::time::sleep(self.remote.at_ease(BETWEEN)).await;
            }
        }

        // The list as it is there: with the messages of that channel.
        let (items, print) = {
            let st = self.st.lock();
            let mut items: Vec<Item> = st.index.shared().cloned().collect();
            items.retain_mut(|i| i.content.as_mut().is_none_or(|c| c.parts.iter_mut().all(|p| copies.get(&p.msg).map(|m| p.msg = *m).is_some())));
            items.sort_unstable_by_key(|i| i.id);
            let print: [u8; 32] = blake3::hash(&postcard::to_stdvec(&items).expect("can be written")).into();
            (items, print)
        };
        let need = self.needed();
        let whole = need.iter().all(|m| copies.contains_key(m));
        let Some(s) = self.spare().filter(|n| n.channel == s.channel) else { return Ok(()) };
        if print == s.print || listed.is_some_and(|l| l.elapsed() < LISTS) {
            if print == s.print && whole {
                self.with_spare(s.channel, |s| s.whole = now());
            }
            return Ok(());
        }
        let bytes = Index::pack(&items.iter().collect::<Vec<_>>());
        // Up to nothing: whoever opens it looks through all that came after.
        let upto = copies.values().copied().max().unwrap_or(0);
        let label = ListLabel { sid: Id::new(), made: now(), device: self.device, upto, items: items.iter().filter(|i| !i.is_dir()).count() as u32 };
        let up = self.send_list_blocks(&bytes, &label).await?;
        let m = self.remote.spare_send(&up, &format!("{:016x}.shelf", up.file as u64), &Caption::List(label).text(&self.label_key)).await?;
        self.remote.spare_pin(m).await?;
        *listed = Some(Instant::now());
        let old = s.lists.clone();
        self.with_spare(s.channel, |s| {
            s.lists = vec![m];
            s.print = print;
            if whole {
                s.whole = now();
            }
        });
        // What the list there no longer speaks of can go.
        let need: HashSet<i32> = need.into_iter().collect();
        let left: Vec<(i32, i32)> = copies.iter().filter(|(a, _)| !need.contains(a)).map(|(a, b)| (*a, *b)).collect();
        let drop: Vec<i32> = old.into_iter().chain(left.iter().map(|l| l.1)).collect();
        for some in drop.chunks(100) {
            self.remote.spare_delete(some).await?;
        }
        left.iter().for_each(|l| {
            copies.remove(&l.0);
        });
        self.keep_copies(&copies);
        Ok(())
    }

    /// Seals and sends the blocks of a list. It still has to be posted.
    pub(super) async fn send_list_blocks(&self, bytes: &[u8], label: &ListLabel) -> Result<Upload, Error> {
        let up = Upload { file: i64::from_le_bytes(crypto::random()), bytes: bytes.chunks(BLOCK_PLAIN).map(|c| crypto::sealed_len(c.len() as u64)).sum() };
        for (n, c) in bytes.chunks(BLOCK_PLAIN).enumerate() {
            let sealed = crypto::seal_block(&self.list_key, &label.sid.0, n as u64, c);
            let len = sealed.len();
            self.remote.upload_block(&up, n as i32, sealed).await?;
            self.up.add(len);
        }
        Ok(up)
    }

    /// The same, to be sent again. What wasn't sealed is from now on.
    fn anew(&self, mut c: Content) -> Content {
        c.parts.clear();
        if c.is_sealed() { c } else { Content { facts: c.facts, ..Content::new(c.size, self.part_blocks) } }
    }

    /// Goes on with the spare channel in place of the main one, which is lost.
    /// The engine has to be opened anew afterwards, with that channel.
    /// Returns it, and how many files weren't copied in time and aren't here
    /// either.
    pub async fn move_to_spare(&self) -> Option<(i64, String, usize)> {
        let s = self.spare()?;
        let copies = self.copies();
        let tasks: Vec<_> = self.tasks.lock().drain(..).collect();
        tasks.iter().for_each(|t| t.abort());
        self.ups.lock().drain().for_each(|(_, t)| t.abort());
        self.commit_works();
        let mut lost = 0;
        {
            let mut st = self.st.lock();
            let st = &mut *st;
            let all: Vec<Id> = st.index.every().filter(|i| i.is_up() && !i.is_dir()).map(|i| i.id).collect();
            // Half sent parts belong to the old channel.
            let going: Vec<Id> = st.here.iter().filter(|(_, h)| h.pending.is_some()).map(|(id, _)| *id).collect();
            for id in &going {
                st.set_here(*id, |h| {
                    h.pending.iter_mut().for_each(|p| {
                        p.content.parts.clear();
                        p.going = None;
                        p.from = 0;
                    })
                });
            }
            for id in all {
                let Some(mut c) = st.index.get(id).and_then(|i| i.content.clone()) else { continue };
                let was = c.sid;
                let there = c.parts.iter_mut().fold(true, |ok, p| {
                    p.msg = copies.get(&p.msg).copied().unwrap_or(0);
                    ok && p.msg > 0
                });
                if !there && !going.contains(&id) && self.cache.peek(c.sid, c.size).is_some_and(|b| b.is_whole()) {
                    // It's here: send it again.
                    c = self.anew(c);
                    if c.sid != was && self.cache.adopt(c.sid, &self.cache.path(was)).is_ok() {
                        self.cache.remove(was);
                    }
                    let content = c.clone();
                    st.set_here(id, |h| h.pending = Some(Pending { content, source: Source::Cache, going: None, queued: now(), paused: false, failed: None, from: 0 }));
                } else if !there
                    && !going.contains(&id)
                    && let Some((path, stamp)) = st.good_origin(&c)
                {
                    // Or where it was added from.
                    c = self.anew(c);
                    let content = c.clone();
                    st.set_here(id, |h| h.pending = Some(Pending { content, source: Source::File { path, stamp }, going: None, queued: now(), paused: false, failed: None, from: 0 }));
                } else if !there && !going.contains(&id) {
                    lost += 1;
                }
                st.index.edit(id, false, |i| i.content = Some(c));
            }
            st.lists = s.lists.clone();
            st.litter.clear();
            let ix = &st.index;
            ix.set_meta("lists", &st.lists);
            ix.set_meta("litter", &st.litter);
            ix.set_meta("unpublished", &true);
            ix.set_meta("spare", &None::<Spare>);
            ix.set_meta("spare_map", &Vec::<(i32, i32)>::new());
        }
        self.cache.save_maps();
        self.remote.close();
        Some((s.channel, s.title, lost))
    }
}
