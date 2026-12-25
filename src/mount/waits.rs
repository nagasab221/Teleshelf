//! Programs that stand still because a file has to come from the channel
//! first. Most of them read in their window's own thread, so to the person it
//! looks as if they had crashed. A small window of ours says what's going on,
//! and lets them stop it.

use crate::app::show;
use crate::engine::{Engine, Meter};
use crate::model::Id;
use crate::os::{self, Note};
use parking_lot::Mutex;
use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};
use tokio::sync::watch;

const TICK: Duration = Duration::from_millis(250);
/// It's shown if a program spent `SLOW` of the last `LOOKS` ticks waiting. A
/// player that's a little ahead of the line doesn't.
const LOOKS: usize = 12;
const SLOW: usize = 5;
/// For so long nothing was wanted: the program goes on.
const QUIET: Duration = Duration::from_millis(1500);
/// The same after it was stopped, as some try again a few times.
const QUIET_STOPPED: Duration = Duration::from_secs(3);

pub struct Waits {
    e: Weak<Engine>,
    rt: tokio::runtime::Handle,
    all: Mutex<HashMap<u32, Arc<Wait>>>,
}

/// One program, for as long as it's waiting now and then.
pub struct Wait {
    e: Weak<Engine>,
    /// `None` if nobody sits in front of it.
    who: Option<String>,
    now: Mutex<Now>,
    stop: watch::Sender<bool>,
    over: AtomicBool,
    shown: AtomicBool,
}

struct Now {
    /// What's being waited for, once for each time it was asked for.
    ids: Vec<Id>,
    last: Id,
    at: Instant,
}

/// Somebody waits for as long as this is there.
pub struct Waiting {
    w: Arc<Wait>,
    id: Id,
}

impl Drop for Waiting {
    fn drop(&mut self) {
        let mut n = self.w.now.lock();
        if let Some(k) = n.ids.iter().position(|i| *i == self.id) {
            n.ids.swap_remove(k);
        }
        n.at = Instant::now();
    }
}

impl Waiting {
    /// Comes back once the person doesn't want to wait any longer.
    pub async fn stopped(&self) {
        let mut s = self.w.stop.subscribe();
        if s.wait_for(|s| *s).await.is_err() {
            std::future::pending::<()>().await;
        }
    }
}

impl Waits {
    pub fn new(e: &Arc<Engine>, rt: tokio::runtime::Handle) -> Arc<Waits> {
        Arc::new(Waits { e: Arc::downgrade(e), rt, all: Default::default() })
    }

    /// The program with this number begins to wait for a file.
    pub fn begin(self: &Arc<Self>, pid: u32, id: Id) -> Waiting {
        let mut all = self.all.lock();
        let w = all.entry(pid).or_insert_with(|| {
            let w = Arc::new(Wait {
                e: self.e.clone(),
                who: os::program(pid),
                now: Mutex::new(Now { ids: vec![], last: id, at: Instant::now() }),
                stop: watch::channel(false).0,
                over: AtomicBool::new(false),
                shown: AtomicBool::new(false),
            });
            self.rt.spawn(look_after(Arc::downgrade(self), pid, w.clone()));
            w
        });
        let mut n = w.now.lock();
        n.ids.push(id);
        (n.last, n.at) = (id, Instant::now());
        drop(n);
        Waiting { w: w.clone(), id }
    }

    /// Everything that's waiting is let go, as the folder is going away.
    pub fn close(&self) {
        self.all.lock().values().for_each(|w| w.over.store(true, Relaxed));
    }

    #[cfg(test)]
    pub fn of(&self, pid: u32) -> Option<Arc<Wait>> {
        self.all.lock().get(&pid).cloned()
    }
}

async fn look_after(all: Weak<Waits>, pid: u32, w: Arc<Wait>) {
    let mut seen = VecDeque::new();
    loop {
        tokio::time::sleep(TICK).await;
        let Some(all) = all.upgrade() else { break };
        {
            // Nobody can begin in between.
            let mut all = all.all.lock();
            let n = w.now.lock();
            let quiet = if *w.stop.borrow() { QUIET_STOPPED } else { QUIET };
            if n.ids.is_empty() && n.at.elapsed() > quiet {
                all.remove(&pid);
                break;
            }
            seen.push_back(!n.ids.is_empty());
        }
        if seen.len() > LOOKS {
            seen.pop_front();
        }
        if w.who.is_some() && !w.shown.load(Relaxed) && seen.iter().filter(|b| **b).count() >= SLOW {
            w.shown.store(true, Relaxed);
            let w = w.clone();
            let _ = std::thread::Builder::new().name("waiting".into()).spawn(move || w.show());
        }
    }
    w.over.store(true, Relaxed);
}

impl Wait {
    pub fn stop(&self) {
        self.stop.send_replace(true);
    }
    #[cfg(test)]
    pub fn is_shown(&self) -> bool {
        self.shown.load(Relaxed)
    }

    fn show(&self) {
        let (meter, last) = (Meter::default(), Mutex::new((Id::ROOT, 0)));
        let pace = (Mutex::new(Instant::now()), AtomicU64::new(0));
        let look = || {
            let e = self.e.upgrade().filter(|_| !self.over.load(Relaxed))?;
            let id = self.now.lock().last;
            let got = e.cached(id);
            {
                let mut l = last.lock();
                if l.0 == id {
                    meter.add(got.saturating_sub(l.1) as usize);
                }
                *l = (id, got);
            }
            let mut at = pace.0.lock();
            if pace.1.load(Relaxed) == 0 || at.elapsed() > Duration::from_secs(2) {
                *at = Instant::now();
                pace.1.store(show::about(meter.speed() as f64), Relaxed);
            }
            let offline = e.remote.status().borrow().offline;
            let name = e.look(|ix| ix.get(id).map(|i| i.name.clone()))?;
            Some(self.note(&name, got, e.size(id), pace.1.load(Relaxed), offline))
        };
        if os::progress("Stop", look) {
            self.stop();
        }
    }

    /// What's said about it.
    fn note(&self, name: &str, got: u64, size: u64, speed: u64, offline: bool) -> Note {
        let who = self.who.as_deref().unwrap_or("A program");
        let far = match show::part_of(got, size) {
            _ if got >= size => format!("{}, all here", show::size(size)),
            far if offline => format!("{far}, waiting for a connection"),
            far if speed > 1000 => format!("{far}, {}/s", show::size(speed)),
            far => far,
        };
        Note { head: format!("{who} is waiting for {name}"), body: format!("{far}\n\nIt's only in the cloud, so Teleshelf is getting it. Until it's here, {who} may not respond."), part: got as f32 / size.max(1) as f32 }
    }
}
