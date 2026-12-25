//! Talking to Telegram as a bot, over its own protocol (MTProto).
//!
//! Every request goes through [`Tg::call`], which waits as long as Telegram
//! asks, opens lost connections again and tells what can't be helped from what
//! passes by itself.

use crate::model::{Facts, now};
use grammers_mtsender::{ConnectionParams, InvocationError, NoRetries, RpcError, SenderPool, SenderPoolFatHandle};
use grammers_session::storages::MemorySession;
use grammers_session::types::DcOption;
use grammers_session::updates::UpdatesLike;
use grammers_session::{Session, SessionData};
use grammers_tl_types as tl;
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, VecDeque};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU64, Ordering::Relaxed};
use std::time::{Duration, Instant};
use tl::enums as e;
use tl::functions as f;
use tl::Identifiable;
use tl::types as t;
use tokio::sync::{mpsc, oneshot, watch};

#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Creds {
    pub api_id: i32,
    pub api_hash: String,
    pub bot_token: String,
}

/// The logged-in connection, kept so that starting again doesn't sign in anew
/// (Telegram limits how often a bot may).
#[derive(Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
pub struct Login {
    pub home: i32,
    /// Datacentre and its key, as base64.
    pub keys: Vec<(i32, String)>,
}

/// What won't get better by trying again.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Trouble {
    /// The API ID or hash is wrong.
    BadApi,
    /// The bot's token is wrong, replaced or the bot is gone.
    BadBot,
    /// The bot isn't in the channel, or the channel is gone.
    NoChannel,
    /// It's there, but may not do what's needed.
    NoRights,
}

impl std::fmt::Display for Trouble {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Trouble::BadApi => "Telegram doesn't accept the API ID and hash. Check both at my.telegram.org.",
            Trouble::BadBot => "Telegram doesn't accept the bot token. It may have been replaced, or the bot was removed.",
            Trouble::NoChannel => "The bot can't reach the channel. Check that it's still an admin there.",
            Trouble::NoRights => "The bot may not do this in the channel. It needs to post, edit and delete messages.",
        })
    }
}

#[derive(Clone, Debug)]
pub enum Error {
    Trouble(Trouble),
    /// No connection within the time given.
    Offline(String),
    Rpc(RpcError),
    /// An answer that makes no sense.
    Odd(String),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::Trouble(t) => t.fmt(f),
            Error::Offline(why) => write!(f, "No connection to Telegram ({why})"),
            Error::Rpc(e) => write!(f, "Telegram said no: {}", e.name),
            Error::Odd(s) => write!(f, "Telegram sent something unexpected: {s}"),
        }
    }
}
impl std::error::Error for Error {}
pub type Result<T> = std::result::Result<T, Error>;

/// `TELESHELF_LOG=1` tells of every request.
fn log_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("TELESHELF_LOG").is_some())
}

fn odd<T>(s: impl std::fmt::Debug) -> Result<T> {
    let mut s = format!("{s:?}");
    s.truncate(s.char_indices().nth(200).map_or(s.len(), |c| c.0));
    Err(Error::Odd(s))
}

fn sort_out(e: RpcError) -> Error {
    let has = |l: &[&str]| l.iter().any(|n| e.is(n));
    if has(&["API_ID_INVALID", "API_ID_PUBLISHED_FLOOD"]) {
        Error::Trouble(Trouble::BadApi)
    } else if has(&["ACCESS_TOKEN_*", "AUTH_KEY_UNREGISTERED", "SESSION_REVOKED", "SESSION_EXPIRED", "USER_DEACTIVATED*", "AUTH_KEY_INVALID"]) {
        Error::Trouble(Trouble::BadBot)
    } else if has(&["CHANNEL_PRIVATE", "CHANNEL_INVALID", "CHAT_ID_INVALID", "PEER_ID_INVALID", "USER_NOT_PARTICIPANT", "CHANNEL_PUBLIC_GROUP_NA"]) {
        Error::Trouble(Trouble::NoChannel)
    } else if has(&["CHAT_ADMIN_REQUIRED", "CHAT_WRITE_FORBIDDEN", "MESSAGE_DELETE_FORBIDDEN", "CHAT_SEND_*", "RIGHT_FORBIDDEN", "USER_BANNED_IN_CHANNEL"]) {
        Error::Trouble(Trouble::NoRights)
    } else {
        Error::Rpc(e)
    }
}

/// One connection of its own. More of them carry more at once.
struct Link {
    session: Arc<MemorySession>,
    api_id: i32,
    live: Mutex<Live>,
    /// When it last gave an answer.
    heard: Mutex<Instant>,
    /// Datacentres this login was brought to.
    brought: tokio::sync::Mutex<Vec<i32>>,
}

struct Live {
    turn: u64,
    pool: SenderPoolFatHandle,
    task: tokio::task::JoinHandle<()>,
}

fn open_pool(session: &Arc<MemorySession>, api_id: i32, updates: Option<mpsc::UnboundedSender<UpdatesLike>>) -> (SenderPoolFatHandle, tokio::task::JoinHandle<()>) {
    let mut params = ConnectionParams::default();
    params.device_model = "Teleshelf".into();
    params.app_version = env!("CARGO_PKG_VERSION").into();
    params.retry_policy = Box::new(NoRetries);
    let pool = SenderPool::with_configuration(session.clone(), api_id, params);
    let (runner, mut from) = (pool.runner, pool.updates);
    let task = tokio::spawn(async move {
        let run = runner.run();
        tokio::pin!(run);
        loop {
            tokio::select! {
                _ = &mut run => return,
                u = from.recv() => match (u, &updates) {
                    (Some(u), Some(to)) => { let _ = to.send(u); }
                    (Some(_), None) => {}
                    (None, _) => { run.await; return }
                }
            }
        }
    });
    (pool.handle, task)
}

impl Drop for Link {
    fn drop(&mut self) {
        self.live.lock().task.abort();
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Doc {
    id: i64,
    hash: i64,
    reference: Vec<u8>,
    dc: i32,
    pub size: u64,
    pub name: String,
    pub mime: String,
    pub facts: Facts,
    /// Which of its sizes, if it was sent as a photo and not as a file.
    photo: Option<String>,
    /// Which of them is the preview.
    thumb: Option<String>,
    pub sticker: bool,
}

impl Doc {
    #[cfg(any(test, debug_assertions))]
    pub fn pretend(size: u64, name: &str) -> Doc {
        let mime = if name.is_empty() { "image/jpeg" } else { "" };
        Doc { id: 0, hash: 0, reference: vec![], dc: 0, size, name: name.into(), mime: mime.into(), facts: Facts::default(), photo: None, thumb: None, sticker: false }
    }

    fn document(d: t::Document) -> Doc {
        let mut doc = Doc { id: d.id, hash: d.access_hash, reference: d.file_reference, dc: d.dc_id, size: d.size as u64, name: String::new(), mime: d.mime_type, facts: Facts::default(), photo: None, thumb: best(&sizes(d.thumbs.as_deref().unwrap_or_default())), sticker: false };
        let f = &mut doc.facts;
        for a in d.attributes {
            match a {
                e::DocumentAttribute::Filename(n) => doc.name = n.file_name,
                e::DocumentAttribute::ImageSize(s) => (f.width, f.height) = (s.w as u32, s.h as u32),
                e::DocumentAttribute::Video(v) => *f = Facts { width: v.w as u32, height: v.h as u32, length: (v.duration * 1000.0) as u32 },
                e::DocumentAttribute::Audio(a) => f.length = a.duration as u32 * 1000,
                e::DocumentAttribute::Sticker(_) | e::DocumentAttribute::CustomEmoji(_) => doc.sticker = true,
                _ => {}
            }
        }
        doc
    }

    fn photo(p: t::Photo) -> Option<Doc> {
        let all = sizes(&p.sizes);
        let (kind, w, h, size) = all.iter().max_by_key(|s| (s.1 as u64 * s.2 as u64, s.3))?.clone();
        Some(Doc { id: p.id, hash: p.access_hash, reference: p.file_reference, dc: p.dc_id, size, name: String::new(), mime: "image/jpeg".into(), facts: Facts { width: w, height: h, length: 0 }, photo: Some(kind), thumb: best(&all), sticker: false })
    }

    /// Where Telegram has it, or its preview.
    fn place(&self, preview: bool) -> e::InputFileLocation {
        let (id, access_hash, file_reference) = (self.id, self.hash, self.reference.clone());
        let size = |of: &Option<String>| of.clone().unwrap_or_default();
        match &self.photo {
            Some(_) => t::InputPhotoFileLocation { id, access_hash, file_reference, thumb_size: size(if preview { &self.thumb } else { &self.photo }) }.into(),
            None => t::InputDocumentFileLocation { id, access_hash, file_reference, thumb_size: if preview { size(&self.thumb) } else { String::new() } }.into(),
        }
    }
}

/// Those that have to be fetched: name, width, height, bytes.
fn sizes(l: &[e::PhotoSize]) -> Vec<(String, u32, u32, u64)> {
    let mut v = vec![];
    for s in l {
        match s {
            e::PhotoSize::Size(s) => v.push((s.r#type.clone(), s.w as u32, s.h as u32, s.size as u64)),
            e::PhotoSize::Progressive(s) => v.push((s.r#type.clone(), s.w as u32, s.h as u32, s.sizes.last().copied().unwrap_or(0) as u64)),
            _ => {}
        }
    }
    v
}

/// The smallest that's still large enough for a preview, or the largest.
fn best(l: &[(String, u32, u32, u64)]) -> Option<String> {
    let side = |s: &&(String, u32, u32, u64)| s.1.max(s.2);
    let l = || l.iter().filter(|s| s.3 > 0 && s.3 < crate::crypto::BLOCK as u64);
    l().filter(|s| side(s) >= crate::media::SIDE).min_by_key(side).or_else(|| l().max_by_key(side)).map(|s| s.0.clone())
}

#[derive(Clone, Debug, PartialEq)]
pub struct Message {
    pub id: i32,
    pub text: String,
    pub doc: Option<Doc>,
    /// Milliseconds since 1970. Of something passed on, when it was first sent.
    pub date: i64,
}

/// A document on its way up.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Upload {
    pub file: i64,
    pub bytes: u64,
}

impl Upload {
    pub fn blocks(&self) -> i32 {
        self.bytes.div_ceil(crate::crypto::BLOCK as u64) as i32
    }
    /// Telegram has two ways, and wants the second above 10 MB.
    fn big(&self) -> bool {
        self.bytes > 10 << 20
    }
}

/// How things stand, for the window to show.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Status {
    pub offline: bool,
    /// Telegram asked for a pause until then (milliseconds since 1970).
    pub paused_until: i64,
    pub trouble: Option<Trouble>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Channel {
    pub id: i64,
    pub title: String,
}

/// How long to keep trying without a connection.
#[derive(Clone, Copy)]
pub enum Patience {
    /// Someone is waiting for it.
    For(Duration),
    /// It can wait for tomorrow.
    Endless,
}

pub struct Tg {
    creds: Creds,
    main: Link,
    movers: Vec<Link>,
    next: AtomicU64,
    pub me: Mutex<String>,
    channel: Mutex<Option<(i64, i64)>>,
    spare: Mutex<Option<(i64, i64)>>,
    docs: Mutex<HashMap<i32, Doc>>,
    lookups: Lookups,
    /// Which kinds of requests have to wait, and until when.
    gates: Mutex<HashMap<u32, Instant>>,
    status: watch::Sender<Status>,
    heard: Mutex<Option<mpsc::UnboundedReceiver<UpdatesLike>>>,
    outbox: Mutex<VecDeque<Letter>>,
    posting: Arc<tokio::sync::Mutex<()>>,
    /// How long a block takes these days, in milliseconds.
    pace: AtomicU64,
    /// The newest message seen.
    pub top: AtomicI32,
    closing: AtomicBool,
}

/// A document waiting to be posted.
struct Letter {
    media: e::InputMedia,
    name: String,
    caption: String,
    random: i64,
    done: oneshot::Sender<Result<Message>>,
}

/// Telegram only answers so many questions about messages, however much is in
/// each, and then wants a pause of up to a minute in which nothing opens. A
/// screen full of previews is enough for that. So only one question is on its
/// way at a time, about everything that was wanted meanwhile, and about the
/// messages around it: what's next to it will be looked at next.
#[derive(Default)]
struct Lookups {
    wanted: Mutex<Vec<i32>>,
    turn: tokio::sync::Mutex<()>,
}

/// How many messages one question is about. Telegram takes 100.
const TOGETHER: usize = 60;

impl Lookups {
    /// `known` tells what's known of a message, `ask` finds out about many.
    async fn one<T>(&self, msg: i32, patience: Patience, top: impl Fn() -> i32, known: impl Fn(i32) -> Option<T>, ask: impl AsyncFnOnce(Vec<i32>) -> Result<()>) -> Result<Option<T>> {
        self.wanted.lock().push(msg);
        let _turn = match patience {
            Patience::Endless => self.turn.lock().await,
            Patience::For(d) => tokio::time::timeout(d, self.turn.lock()).await.map_err(|_| Error::Offline("others are waiting too".into()))?,
        };
        // Whoever went before may have asked for it as well.
        if let Some(x) = known(msg) {
            return Ok(Some(x));
        }
        let mut ids = vec![msg];
        let add = |ids: &mut Vec<i32>, n: i32| {
            if ids.len() < TOGETHER && n > 0 && !ids.contains(&n) && known(n).is_none() {
                ids.push(n);
            }
        };
        // Those that don't fit find out for themselves when it's their turn.
        std::mem::take(&mut *self.wanted.lock()).into_iter().for_each(|n| add(&mut ids, n));
        // Nothing newer than what was seen: that's for the scan to find.
        let top = top().max(msg);
        for by in 1..=TOGETHER as i32 {
            add(&mut ids, msg - by);
            if msg + by <= top {
                add(&mut ids, msg + by);
            }
        }
        ask(ids).await?;
        Ok(known(msg))
    }
}

/// Connections for moving files. One alone carries about a third of what four
/// do on a long line.
const MOVERS: usize = 4;

impl Tg {
    /// Doesn't connect yet.
    pub fn new(creds: Creds, login: Option<Login>) -> Arc<Tg> {
        use base64::Engine;
        let fresh = || {
            let mut d = SessionData::default();
            if let Some(l) = &login {
                d.home_dc = l.home;
                for (dc, k) in &l.keys {
                    let key = base64::engine::general_purpose::STANDARD.decode(k).ok().and_then(|k| <[u8; 256]>::try_from(k).ok());
                    if let Some(o) = d.dc_options.get_mut(dc) {
                        o.auth_key = key;
                    }
                }
            }
            Arc::new(MemorySession::from(d))
        };
        let (tx, rx) = mpsc::unbounded_channel();
        let link = |updates: Option<mpsc::UnboundedSender<UpdatesLike>>| {
            let session = fresh();
            let (pool, task) = open_pool(&session, creds.api_id, updates);
            Link { session, api_id: creds.api_id, live: Mutex::new(Live { turn: 0, pool, task }), heard: Mutex::new(Instant::now()), brought: Default::default() }
        };
        Arc::new(Tg {
            main: link(Some(tx)),
            movers: (0..MOVERS).map(|_| link(None)).collect(),
            creds,
            next: AtomicU64::new(0),
            me: Default::default(),
            channel: Mutex::new(None),
            spare: Mutex::new(None),
            docs: Default::default(),
            lookups: Default::default(),
            gates: Default::default(),
            status: watch::channel(Status::default()).0,
            heard: Mutex::new(Some(rx)),
            outbox: Default::default(),
            posting: Default::default(),
            pace: AtomicU64::new(2000),
            top: AtomicI32::new(0),
            closing: AtomicBool::new(false),
        })
    }

    pub fn status(&self) -> watch::Receiver<Status> {
        self.status.subscribe()
    }

    fn set_status(&self, f: impl Fn(&mut Status)) {
        self.status.send_if_modified(|s| {
            let was = s.clone();
            f(s);
            *s != was
        });
    }

    fn reset(&self, link: &Link, turn: u64) {
        let mut live = link.live.lock();
        if live.turn == turn {
            live.task.abort();
            // Updates are only needed while setting up, on a connection that
            // has just been made.
            let (pool, task) = open_pool(&link.session, link.api_id, None);
            *live = Live { turn: turn + 1, pool, task };
        }
    }

    async fn call<R: tl::RemoteCall + tl::Identifiable>(&self, link: &Link, dc: Option<i32>, req: &R, limit: Duration, patience: Patience) -> Result<R::Return> {
        let began = Instant::now();
        let (mut lost, mut hiccups, mut signed_in) = (0u32, 0, false);
        loop {
            let until = self.gates.lock().get(&R::CONSTRUCTOR_ID).copied();
            if let Some(wait) = until.and_then(|u| u.checked_duration_since(Instant::now())) {
                if let Patience::For(p) = patience
                    && began.elapsed() + wait > p
                {
                    return Err(Error::Offline(format!("Telegram asked for a pause of {} s", wait.as_secs())));
                }
                tokio::time::sleep(wait).await;
                continue;
            }
            let (turn, pool) = {
                let l = link.live.lock();
                (l.turn, l.pool.clone())
            };
            let to = dc.unwrap_or_else(|| link.session.home_dc_id().unwrap_or(2));
            let asked = Instant::now();
            if log_on() {
                eprintln!("tg … link {:p}: {}", link, std::any::type_name::<R>().rsplit("::").next().unwrap_or(""));
            }
            let answer = tokio::time::timeout(limit, pool.invoke_in_dc(to, req)).await;
            if log_on() {
                let what = std::any::type_name::<R>().rsplit("::").next().unwrap_or("");
                let how = match &answer {
                    Ok(Ok(_)) => "ok".to_string(),
                    Ok(Err(e)) => e.to_string(),
                    Err(_) => "no answer".into(),
                };
                eprintln!("tg {:.1} s, dc {to}, link {:p}: {what}: {how}", asked.elapsed().as_secs_f32(), link);
            }
            if matches!(answer, Ok(Ok(_) | Err(InvocationError::Rpc(_)))) {
                *link.heard.lock() = Instant::now();
            }
            let why = match answer {
                Ok(Ok(v)) => {
                    self.set_status(|s| {
                        s.offline = false;
                        s.trouble = None;
                    });
                    return Ok(v);
                }
                Ok(Err(InvocationError::Rpc(err))) if err.code == 420 => {
                    let secs = err.value.unwrap_or(5) as u64;
                    if err.name.contains("PREMIUM") {
                        // Only slows down files, and says for how long.
                        tokio::time::sleep(Duration::from_secs(secs.min(60))).await;
                        continue;
                    }
                    let until = Instant::now() + Duration::from_secs(secs) + Duration::from_millis(500);
                    self.gates.lock().insert(R::CONSTRUCTOR_ID, until);
                    let at = now() + secs as i64 * 1000;
                    self.set_status(|s| s.paused_until = s.paused_until.max(at));
                    continue;
                }
                Ok(Err(InvocationError::Rpc(err))) if err.code >= 500 || err.code < 0 || err.is("TIMEOUT") || err.is("*_CALL_FAIL") => {
                    hiccups += 1;
                    if hiccups > 6 {
                        return Err(Error::Rpc(err));
                    }
                    tokio::time::sleep(Duration::from_millis(400 << hiccups)).await;
                    continue;
                }
                Ok(Err(InvocationError::Rpc(err))) if err.is("AUTH_KEY_UNREGISTERED") && !signed_in && R::CONSTRUCTOR_ID != f::auth::ImportBotAuthorization::CONSTRUCTOR_ID => {
                    signed_in = true;
                    let home = link.session.home_dc_id().unwrap_or(2);
                    if to != home {
                        Box::pin(self.bring(link, to)).await?;
                    } else {
                        Box::pin(self.sign_in(link)).await?;
                    }
                    continue;
                }
                Ok(Err(InvocationError::Rpc(err))) => {
                    self.set_status(|s| s.offline = false);
                    let e = sort_out(err);
                    if let Error::Trouble(t) = e {
                        self.set_status(|s| s.trouble = Some(t));
                    }
                    return Err(e);
                }
                Ok(Err(e)) => e.to_string(),
                Err(_) => "no answer".into(),
            };
            if self.closing.load(Relaxed) {
                return Err(Error::Offline("closing".into()));
            }
            self.reset(link, turn);
            lost += 1;
            if lost > 1 {
                self.set_status(|s| s.offline = true);
            }
            let wait = Duration::from_millis((250u64 << lost.min(7)).min(20_000));
            if let Patience::For(p) = patience
                && began.elapsed() + wait > p
            {
                return Err(Error::Offline(why));
            }
            tokio::time::sleep(wait).await;
        }
    }

    async fn ask<R: tl::RemoteCall + tl::Identifiable>(&self, req: &R, patience: Patience) -> Result<R::Return> {
        self.call(&self.main, None, req, Duration::from_secs(30), patience).await
    }

    /// Opens the connections for files before the first one is asked for: far
    /// from Telegram that alone takes seconds.
    pub fn warm_up(self: &Arc<Self>) {
        for n in 0..self.movers.len() {
            let t = self.clone();
            tokio::spawn(async move {
                let d = Duration::from_secs(20);
                let _ = t.call(&t.movers[n], None, &f::help::GetConfig {}, d, Patience::For(d)).await;
            });
        }
    }

    fn mover(&self) -> &Link {
        &self.movers[self.next.fetch_add(1, Relaxed) as usize % self.movers.len()]
    }

    /// Signs in with the bot's token on this connection.
    async fn sign_in(&self, link: &Link) -> Result<()> {
        let req = f::auth::ImportBotAuthorization { flags: 0, api_id: self.creds.api_id, api_hash: self.creds.api_hash.clone(), bot_auth_token: self.creds.bot_token.clone() };
        for _ in 0..3 {
            match self.call(link, None, &req, Duration::from_secs(30), Patience::For(Duration::from_secs(40))).await {
                Ok(e::auth::Authorization::Authorization(a)) => {
                    if let e::User::User(u) = a.user {
                        *self.me.lock() = u.username.unwrap_or_default();
                    }
                    return Ok(());
                }
                Ok(other) => return odd(other),
                Err(Error::Rpc(e)) if e.code == 303 => {
                    let dc = e.value.unwrap_or(2) as i32;
                    let _ = link.session.set_home_dc_id(dc).await;
                }
                Err(e) => return Err(e),
            }
        }
        odd("sent from one datacentre to the next")
    }

    /// Brings the login to another datacentre, where some files may be.
    async fn bring(&self, link: &Link, dc: i32) -> Result<()> {
        let mut brought = link.brought.lock().await;
        if brought.contains(&dc) {
            return Ok(());
        }
        let short = Patience::For(Duration::from_secs(40));
        let e::auth::ExportedAuthorization::Authorization(a) = self.call(link, None, &f::auth::ExportAuthorization { dc_id: dc }, Duration::from_secs(20), short).await?;
        self.call(link, Some(dc), &f::auth::ImportAuthorization { id: a.id, bytes: a.bytes }, Duration::from_secs(20), short).await?;
        brought.push(dc);
        Ok(())
    }

    /// Makes sure we're logged in; signs in only if the kept login is no good.
    pub async fn connect(&self, patience: Patience) -> Result<()> {
        let kept = self.main.session.home_dc_id().ok().and_then(|h| self.main.session.dc_option(h).ok().flatten()).is_some_and(|o| o.auth_key.is_some());
        if !kept {
            self.sign_in(&self.main).await?;
        }
        // Signs in by itself if it has to; tells who we are either way.
        let me = self.ask(&f::users::GetUsers { id: vec![e::InputUser::UserSelf] }, patience).await?;
        if let Some(e::User::User(u)) = me.into_iter().next() {
            *self.me.lock() = u.username.unwrap_or_default();
        }
        self.share_login().await;
        Ok(())
    }

    /// Checks the API ID and hash alone, without signing in as anybody.
    pub async fn check_api(&self) -> Result<()> {
        let req = f::auth::ExportLoginToken { api_id: self.creds.api_id, api_hash: self.creds.api_hash.clone(), except_ids: vec![] };
        let r = self.ask(&req, Patience::For(Duration::from_secs(25))).await;
        self.set_status(|s| s.trouble = None);
        r.map(|_| ())
    }

    /// The movers use the same login as the main connection.
    async fn share_login(&self) {
        let Ok(home) = self.main.session.home_dc_id() else { return };
        let Ok(Some(o)) = self.main.session.dc_option(home) else { return };
        for m in &self.movers {
            let has = m.session.dc_option(home).ok().flatten().is_some_and(|x| x.auth_key == o.auth_key);
            if !has {
                let _ = m.session.set_home_dc_id(home).await;
                let _ = m.session.set_dc_option(&o).await;
            }
        }
    }

    /// For [`Tg::new`] next time.
    pub fn login(&self) -> Login {
        use base64::Engine;
        let home = self.main.session.home_dc_id().unwrap_or(2);
        let key = |dc| -> Option<DcOption> { self.main.session.dc_option(dc).ok().flatten() };
        // Only the home one: the others belong to one connection each.
        let keys = key(home).and_then(|o| o.auth_key).map(|k| (home, base64::engine::general_purpose::STANDARD.encode(k)));
        Login { home, keys: keys.into_iter().collect() }
    }

    // ---- the channel ----

    fn input_channel(&self) -> Result<e::InputChannel> {
        let (id, hash) = self.channel.lock().ok_or(Error::Trouble(Trouble::NoChannel))?;
        Ok(t::InputChannel { channel_id: id, access_hash: hash }.into())
    }
    fn peer(&self) -> Result<e::InputPeer> {
        let (id, hash) = self.channel.lock().ok_or(Error::Trouble(Trouble::NoChannel))?;
        Ok(t::InputPeerChannel { channel_id: id, access_hash: hash }.into())
    }

    /// Checks the channel and what the bot may do there, and uses it from now on.
    pub async fn use_channel(&self, id: i64, patience: Patience) -> Result<Channel> {
        let (c, hash) = self.look_at(id, patience).await?;
        *self.channel.lock() = Some((id, hash));
        Ok(c)
    }

    /// A channel the bot may work in, and its hash.
    async fn look_at(&self, id: i64, patience: Patience) -> Result<(Channel, i64)> {
        // Bots may leave out the hash.
        let r = self.ask(&f::channels::GetChannels { id: vec![t::InputChannel { channel_id: id, access_hash: 0 }.into()] }, patience).await?;
        let chats = match r {
            e::messages::Chats::Chats(c) => c.chats,
            e::messages::Chats::Slice(c) => c.chats,
        };
        let Some(e::Chat::Channel(c)) = chats.into_iter().next() else { return Err(Error::Trouble(Trouble::NoChannel)) };
        if c.left {
            return Err(Error::Trouble(Trouble::NoChannel));
        }
        let may = match &c.admin_rights {
            Some(e::ChatAdminRights::Rights(r)) => (r.post_messages || !c.broadcast) && r.delete_messages && (r.edit_messages || !c.broadcast),
            None => false,
        };
        if !may {
            return Err(Error::Trouble(Trouble::NoRights));
        }
        Ok((Channel { id, title: c.title }, c.access_hash.unwrap_or(0)))
    }

    // ---- the spare channel ----

    /// What goes wrong there is no trouble of the main channel, which the
    /// window would tell of in large letters.
    async fn ask_spare<R: tl::RemoteCall + tl::Identifiable>(&self, req: &R) -> Result<R::Return> {
        let before = self.status.borrow().trouble;
        let r = self.call(&self.main, None, req, Duration::from_secs(60), Patience::For(Duration::from_secs(600))).await;
        if matches!(r, Err(Error::Trouble(_))) {
            self.set_status(|s| s.trouble = before);
        }
        r
    }
    fn spare(&self) -> Result<t::InputPeerChannel> {
        let (channel_id, access_hash) = self.spare.lock().ok_or(Error::Trouble(Trouble::NoChannel))?;
        Ok(t::InputPeerChannel { channel_id, access_hash })
    }
    fn spare_channel(&self) -> Result<e::InputChannel> {
        let p = self.spare()?;
        Ok(t::InputChannel { channel_id: p.channel_id, access_hash: p.access_hash }.into())
    }

    pub async fn spare_open(&self, id: i64) -> Result<Channel> {
        let before = self.status.borrow().trouble;
        let r = self.look_at(id, Patience::For(Duration::from_secs(60))).await;
        if matches!(r, Err(Error::Trouble(_))) {
            self.set_status(|s| s.trouble = before);
        }
        let (c, hash) = r?;
        *self.spare.lock() = Some((id, hash));
        Ok(c)
    }

    /// Telegram does the copying. Without the author, so that the copies
    /// don't hang on the channel they come from.
    pub async fn spare_copy(&self, ids: &[i32]) -> Result<Vec<(i32, i32)>> {
        let mut out = vec![];
        let mut left = vec![ids.to_vec()];
        let mut again = 0;
        while let Some(some) = left.pop() {
            let random: Vec<i64> = some.iter().map(|_| i64::from_le_bytes(crate::crypto::random())).collect();
            let req = f::messages::ForwardMessages {
                silent: true,
                background: false,
                with_my_score: false,
                drop_author: true,
                drop_media_captions: false,
                noforwards: false,
                allow_paid_floodskip: false,
                from_ephemeral: false,
                from_peer: self.peer()?,
                id: some.clone(),
                random_id: random.clone(),
                to_peer: self.spare()?.into(),
                top_msg_id: None,
                reply_to: None,
                schedule_date: None,
                schedule_repeat_period: None,
                send_as: None,
                quick_reply_shortcut: None,
                effect: None,
                video_timestamp: None,
                allow_paid_stars: None,
                suggested_post: None,
            };
            let u = match self.ask_spare(&req).await {
                Ok(e::Updates::Updates(u)) => u.updates,
                Ok(e::Updates::Combined(u)) => u.updates,
                Ok(other) => return odd(other),
                // One of them is gone: find out which.
                Err(Error::Rpc(e)) if e.is("MESSAGE_ID_INVALID") || e.is("MESSAGE_IDS_EMPTY") => {
                    if some.len() > 1 {
                        let (a, b) = some.split_at(some.len() / 2);
                        left.extend([a.to_vec(), b.to_vec()]);
                    }
                    continue;
                }
                // It was done, but the answer was lost. Two copies do no harm.
                Err(Error::Rpc(e)) if e.is("RANDOM_ID_DUPLICATE") && again < 3 => {
                    again += 1;
                    left.push(some);
                    continue;
                }
                Err(e) => return Err(e),
            };
            for u in u {
                if let e::Update::MessageId(m) = u
                    && let Some(n) = random.iter().position(|r| *r == m.random_id)
                {
                    out.push((some[n], m.id));
                }
            }
        }
        Ok(out)
    }

    pub async fn spare_send(&self, up: &Upload, name: &str, caption: &str) -> Result<i32> {
        let req = f::messages::SendMedia {
            silent: true,
            background: false,
            clear_draft: false,
            noforwards: false,
            update_stickersets_order: false,
            invert_media: false,
            allow_paid_floodskip: false,
            peer: self.spare()?.into(),
            reply_to: None,
            media: Tg::document(up, name).into(),
            message: caption.into(),
            random_id: i64::from_le_bytes(crate::crypto::random()),
            reply_markup: None,
            entities: None,
            schedule_date: None,
            schedule_repeat_period: None,
            send_as: None,
            quick_reply_shortcut: None,
            effect: None,
            allow_paid_stars: None,
            suggested_post: None,
        };
        let u = self.ask_spare(&req).await?;
        Tg::sent(u).last().copied().map_or_else(|| odd("no message came back"), Ok)
    }

    pub async fn spare_pinned(&self) -> Result<Option<Message>> {
        let req = f::channels::GetMessages { channel: self.spare_channel()?, id: vec![e::InputMessage::Pinned] };
        match self.ask_spare(&req).await {
            Err(Error::Rpc(e)) if e.is("MESSAGE_IDS_EMPTY") => Ok(None),
            r => Ok(Tg::list(r?).into_iter().next()),
        }
    }

    pub async fn spare_read(&self, m: &Message, at: u64, len: usize) -> Result<Vec<u8>> {
        let Some(doc) = &m.doc else { return odd("no document") };
        let req = f::upload::GetFile { precise: true, cdn_supported: false, location: doc.place(false), offset: at as i64, limit: aligned_len(len) };
        match self.get_file(doc.dc, &req, Patience::For(Duration::from_secs(120))).await? {
            e::upload::File::File(f) => {
                let mut b = f.bytes;
                b.truncate(len);
                Ok(b)
            }
            other => odd(other),
        }
    }

    pub async fn spare_pin(&self, id: i32) -> Result<()> {
        let req = f::messages::UpdatePinnedMessage { silent: true, unpin: false, pm_oneside: false, peer: self.spare()?.into(), id };
        self.ask_spare(&req).await.map(|_| ())
    }

    pub async fn spare_delete(&self, ids: &[i32]) -> Result<()> {
        self.ask_spare(&f::channels::DeleteMessages { channel: self.spare_channel()?, id: ids.to_vec() }).await.map(|_| ())
    }

    /// Waits until the bot hears of a channel: it was added to one, or
    /// something was posted in one it's in. `but` this one.
    pub async fn hear_channel(&self, but: Option<i64>) -> Result<Channel> {
        /// Puts it back, even if whoever listens goes away.
        struct Ear<'a>(&'a Mutex<Option<mpsc::UnboundedReceiver<UpdatesLike>>>, Option<mpsc::UnboundedReceiver<UpdatesLike>>);
        impl Drop for Ear<'_> {
            fn drop(&mut self) {
                *self.0.lock() = self.1.take();
            }
        }
        let taken = self.heard.lock().take();
        if taken.is_none() {
            return odd("already listening");
        }
        let mut ear = Ear(&self.heard, taken);
        let rx = ear.1.as_mut().expect("just taken");
        let found = loop {
            // Without this, nothing is sent our way.
            self.ask(&f::updates::GetState {}, Patience::Endless).await?;
            let next = tokio::time::timeout(Duration::from_secs(60), rx.recv()).await;
            let Ok(Some(u)) = next else {
                if next.is_ok() {
                    // The connection was replaced; its updates don't come here.
                    tokio::time::sleep(Duration::from_secs(5)).await;
                }
                continue;
            };
            let UpdatesLike::Updates(u) = u else { continue };
            let chats = match u {
                e::Updates::Updates(u) => u.chats,
                e::Updates::Combined(u) => u.chats,
                _ => continue,
            };
            if let Some(c) = chats.into_iter().find_map(|c| if let e::Chat::Channel(c) = c { (!c.left && Some(c.id) != but).then_some(c) } else { None }) {
                break Channel { id: c.id, title: c.title };
            }
        };
        Ok(found)
    }

    fn message(m: e::Message) -> Option<Message> {
        let e::Message::Message(m) = m else { return None };
        let doc = match m.media {
            Some(e::MessageMedia::Document(d)) => match d.document {
                Some(e::Document::Document(d)) => Some(Doc::document(d)),
                _ => None,
            },
            Some(e::MessageMedia::Photo(p)) => match p.photo {
                Some(e::Photo::Photo(p)) => Doc::photo(p),
                _ => None,
            },
            _ => None,
        };
        let first = m.fwd_from.map(|e::MessageFwdHeader::Header(h)| h.date).filter(|d| *d > 0);
        Some(Message { id: m.id, text: m.message, doc, date: first.unwrap_or(m.date) as i64 * 1000 })
    }

    fn remember(&self, m: &Message) {
        self.top.fetch_max(m.id, Relaxed);
        let mut docs = self.docs.lock();
        if docs.len() > 4000 {
            docs.clear();
        }
        if let Some(d) = &m.doc {
            docs.insert(m.id, d.clone());
        }
    }

    fn list(r: e::messages::Messages) -> Vec<Message> {
        let list = match r {
            e::messages::Messages::Messages(m) => m.messages,
            e::messages::Messages::Slice(m) => m.messages,
            e::messages::Messages::ChannelMessages(m) => m.messages,
            e::messages::Messages::NotModified(_) => vec![],
        };
        list.into_iter().filter_map(Tg::message).collect()
    }

    async fn some_messages(&self, ids: Vec<e::InputMessage>, patience: Patience) -> Result<Vec<Message>> {
        let r = self.ask(&f::channels::GetMessages { channel: self.input_channel()?, id: ids }, patience).await?;
        let list = Tg::list(r);
        list.iter().for_each(|m| self.remember(m));
        Ok(list)
    }

    /// At most 100 at a time; those that are gone are left out.
    pub async fn messages(&self, ids: &[i32], patience: Patience) -> Result<Vec<Message>> {
        self.some_messages(ids.iter().map(|&id| t::InputMessageId { id }.into()).collect(), patience).await
    }

    pub async fn pinned(&self, patience: Patience) -> Result<Option<Message>> {
        match self.some_messages(vec![e::InputMessage::Pinned], patience).await {
            // How it says that nothing is.
            Err(Error::Rpc(e)) if e.is("MESSAGE_IDS_EMPTY") => Ok(None),
            r => Ok(r?.into_iter().next()),
        }
    }

    /// Finds the newest message by posting one and taking it back.
    pub async fn newest(&self) -> Result<i32> {
        let req = f::messages::SendMessage {
            no_webpage: true,
            silent: true,
            background: false,
            clear_draft: false,
            noforwards: false,
            update_stickersets_order: false,
            invert_media: false,
            allow_paid_floodskip: false,
            peer: self.peer()?,
            reply_to: None,
            message: "…".into(),
            random_id: i64::from_le_bytes(crate::crypto::random()),
            reply_markup: None,
            entities: None,
            schedule_date: None,
            schedule_repeat_period: None,
            send_as: None,
            quick_reply_shortcut: None,
            effect: None,
            allow_paid_stars: None,
            suggested_post: None,
            rich_message: None,
        };
        let u = self.ask(&req, Patience::Endless).await?;
        let Some(&m) = Tg::sent(u).last() else { return odd("no message came back") };
        self.top.fetch_max(m, Relaxed);
        self.delete(&[m]).await?;
        Ok(m)
    }

    /// The messages an answer tells of.
    fn sent(u: e::Updates) -> Vec<i32> {
        let list = match u {
            e::Updates::Updates(u) => u.updates,
            e::Updates::Combined(u) => u.updates,
            e::Updates::UpdateShort(u) => vec![u.update],
            e::Updates::UpdateShortSentMessage(m) => return vec![m.id],
            _ => return vec![],
        };
        let mut ids: Vec<i32> = list
            .into_iter()
            .filter_map(|u| match u {
                e::Update::NewChannelMessage(m) => Some(m.message.id()),
                e::Update::MessageId(m) => Some(m.id),
                _ => None,
            })
            .collect();
        ids.sort();
        ids.dedup();
        ids
    }

    pub async fn upload_block(&self, up: &Upload, n: i32, bytes: Vec<u8>) -> Result<()> {
        // Even at 10 KB/s for each of four at once on a connection.
        let limit = Duration::from_secs(200);
        let ok = if up.big() {
            self.call(self.mover(), None, &f::upload::SaveBigFilePart { file_id: up.file, file_part: n, file_total_parts: up.blocks(), bytes }, limit, Patience::Endless).await?
        } else {
            self.call(self.mover(), None, &f::upload::SaveFilePart { file_id: up.file, file_part: n, bytes }, limit, Patience::Endless).await?
        };
        if ok { Ok(()) } else { odd("a block wasn't kept") }
    }

    fn document(up: &Upload, name: &str) -> t::InputMediaUploadedDocument {
        let file: e::InputFile = if up.big() { t::InputFileBig { id: up.file, parts: up.blocks(), name: name.into() }.into() } else { t::InputFile { id: up.file, parts: up.blocks(), name: name.into(), md5_checksum: String::new() }.into() };
        t::InputMediaUploadedDocument {
            nosound_video: false,
            force_file: true,
            spoiler: false,
            file,
            thumb: None,
            mime_type: "application/octet-stream".into(),
            attributes: vec![t::DocumentAttributeFilename { file_name: name.into() }.into()],
            stickers: None,
            video_cover: None,
            video_timestamp: None,
            ttl_seconds: None,
        }
    }

    /// Posts an uploaded document. The same `random` never posts twice.
    ///
    /// Telegram counts posts, some twenty a minute, and takes up to ten
    /// documents in one. So whatever comes while a post is under way, or has
    /// to wait, goes together in the next.
    pub async fn send(self: &Arc<Self>, up: &Upload, name: &str, caption: &str, random: i64) -> Result<Message> {
        let media = Tg::document(up, name);
        // Big files take Telegram a moment to put together.
        let ready = self.call(&self.main, None, &f::messages::UploadMedia { business_connection_id: None, peer: self.peer()?, media: media.into() }, Duration::from_secs(120), Patience::Endless).await?;
        let doc = match ready {
            e::MessageMedia::Document(t::MessageMediaDocument { document: Some(e::Document::Document(d)), .. }) => d,
            m => return odd(m),
        };
        let media = t::InputMediaDocument {
            spoiler: false,
            id: t::InputDocument { id: doc.id, access_hash: doc.access_hash, file_reference: doc.file_reference }.into(),
            video_cover: None,
            video_timestamp: None,
            ttl_seconds: None,
            query: None,
        };
        let (tx, mut rx) = oneshot::channel();
        self.outbox.lock().push_back(Letter { media: media.into(), name: name.into(), caption: caption.into(), random, done: tx });
        loop {
            let turn = tokio::select! {
                biased;
                r = &mut rx => return r.unwrap_or_else(|_| odd("the post was dropped")),
                turn = self.posting.clone().lock_owned() => turn,
            };
            // On its own, so that others' letters arrive even if this upload
            // is stopped.
            let me = self.clone();
            let _ = tokio::spawn(async move {
                let _turn = turn;
                me.post().await
            })
            .await;
        }
    }

    async fn post(&self) {
        let letters: Vec<Letter> = {
            let mut o = self.outbox.lock();
            let n = o.len().min(10);
            o.drain(..n).collect()
        };
        if letters.is_empty() {
            return;
        }
        let r = self.post_these(&letters).await;
        // One bad letter mustn't keep the others from arriving.
        if letters.len() > 1 && matches!(&r, Err(Error::Rpc(_))) {
            for l in letters {
                let r = self.post_these(std::slice::from_ref(&l)).await.and_then(|mut m| m.pop().flatten().map_or_else(|| odd("no message came back"), Ok));
                let _ = l.done.send(r);
            }
            return;
        }
        match r {
            Ok(m) => letters.into_iter().zip(m).for_each(|(l, m)| {
                let _ = l.done.send(m.map_or_else(|| odd("no message came back"), Ok));
            }),
            Err(e) => letters.into_iter().for_each(|l| {
                let _ = l.done.send(Err(e.clone()));
            }),
        }
    }

    async fn post_these(&self, letters: &[Letter]) -> Result<Vec<Option<Message>>> {
        let from = self.top.load(Relaxed);
        let long = Duration::from_secs(60);
        let r = if let [l] = letters {
            let req = f::messages::SendMedia {
                silent: true,
                background: false,
                clear_draft: false,
                noforwards: false,
                update_stickersets_order: false,
                invert_media: false,
                allow_paid_floodskip: false,
                peer: self.peer()?,
                reply_to: None,
                media: l.media.clone(),
                message: l.caption.clone(),
                random_id: l.random,
                reply_markup: None,
                entities: None,
                schedule_date: None,
                schedule_repeat_period: None,
                send_as: None,
                quick_reply_shortcut: None,
                effect: None,
                allow_paid_stars: None,
                suggested_post: None,
            };
            self.call(&self.main, None, &req, long, Patience::Endless).await
        } else {
            let req = f::messages::SendMultiMedia {
                silent: true,
                background: false,
                clear_draft: false,
                noforwards: false,
                update_stickersets_order: false,
                invert_media: false,
                allow_paid_floodskip: false,
                peer: self.peer()?,
                reply_to: None,
                multi_media: letters.iter().map(|l| t::InputSingleMedia { media: l.media.clone(), random_id: l.random, message: l.caption.clone(), entities: None }.into()).collect(),
                schedule_date: None,
                send_as: None,
                quick_reply_shortcut: None,
                effect: None,
                allow_paid_stars: None,
            };
            self.call(&self.main, None, &req, long, Patience::Endless).await
        };
        // Recognised by the name, which is different for each.
        let sort = |found: Vec<Message>| letters.iter().map(|l| found.iter().find(|m| m.doc.as_ref().is_some_and(|d| d.name == l.name)).cloned()).collect::<Vec<_>>();
        match r {
            Ok(u) => Ok(sort(self.messages(&Tg::sent(u), Patience::Endless).await?)),
            // It got there before, but the answer was lost on the way.
            Err(Error::Rpc(e)) if e.is("RANDOM_ID_DUPLICATE") => {
                let mut found = vec![];
                // Lately, or some time before.
                let near = (0..5).map(|s| from + s * 100 + 1).chain((1..30).map(|s| from - s * 100 + 1)).filter(|a| *a > -100);
                for at in near {
                    let ids: Vec<i32> = (at.max(1)..at + 100).collect();
                    found.extend(self.messages(&ids, Patience::Endless).await?.into_iter().filter(|m| letters.iter().any(|l| m.doc.as_ref().is_some_and(|d| d.name == l.name))));
                    if found.len() == letters.len() {
                        break;
                    }
                }
                if found.is_empty() { odd("the message can't be found") } else { Ok(sort(found)) }
            }
            Err(e) => Err(e),
        }
    }

    /// `at` has to be a multiple of 4096. Shorter only at the end.
    pub async fn read(&self, msg: i32, at: u64, len: usize, patience: Patience) -> Result<Vec<u8>> {
        debug_assert!(at % 4096 == 0 && len <= crate::crypto::BLOCK);
        self.read_of(msg, false, at, len, patience).await
    }

    /// The preview Telegram made of a file, if it did.
    pub async fn preview(&self, msg: i32, patience: Patience) -> Result<Option<Vec<u8>>> {
        let known = self.docs.lock().get(&msg).cloned();
        let doc = match known {
            Some(d) => d,
            None => self.fetch_doc(msg, patience).await?,
        };
        if doc.thumb.is_none() {
            return Ok(None);
        }
        self.read_of(msg, true, 0, crate::crypto::BLOCK, patience).await.map(Some)
    }

    async fn read_of(&self, msg: i32, preview: bool, at: u64, len: usize, patience: Patience) -> Result<Vec<u8>> {
        let known = self.docs.lock().get(&msg).cloned();
        let mut doc = match known {
            Some(d) => d,
            None => self.fetch_doc(msg, patience).await?,
        };
        let mut renewed = false;
        loop {
            let req = f::upload::GetFile { precise: true, cdn_supported: false, location: doc.place(preview), offset: at as i64, limit: aligned_len(len) };
            match self.get_file(doc.dc, &req, patience).await {
                Ok(e::upload::File::File(f)) => {
                    let mut b = f.bytes;
                    b.truncate(len);
                    return Ok(b);
                }
                Ok(other) => return odd(other),
                Err(Error::Rpc(e)) if (e.name.starts_with("FILE_REFERENCE") || e.is("FILE_ID_INVALID")) && !renewed => {
                    renewed = true;
                    doc = self.fetch_doc(msg, patience).await?;
                }
                Err(Error::Rpc(e)) if e.code == 303 => doc.dc = e.value.unwrap_or(2) as i32,
                Err(e) => return Err(e),
            }
        }
    }

    /// Now and then a request gets stuck while others fly by. If it takes far
    /// longer than usual, it's sent on another connection as well.
    async fn get_file(&self, dc: i32, req: &f::upload::GetFile, patience: Patience) -> Result<e::upload::File> {
        let began = Instant::now();
        let limit = Duration::from_secs(60);
        let link = self.mover();
        let turn = link.live.lock().turn;
        let first = self.call(link, Some(dc), req, limit, patience);
        tokio::pin!(first);
        let late = Duration::from_millis((self.pace.load(Relaxed) * 3).clamp(5000, 25_000));
        let r = match tokio::time::timeout(late, &mut first).await {
            Ok(r) => r,
            Err(_) => {
                if log_on() {
                    eprintln!("tg late after {:.1} s on {link:p}, asking again", late.as_secs_f32());
                }
                let other = self.call(self.mover(), Some(dc), req, limit, patience);
                tokio::pin!(other);
                tokio::select! {
                    r = &mut first => if r.is_ok() { r } else { other.await },
                    r = &mut other => {
                        // Not a word from it since: it's dead.
                        if r.is_ok() && *link.heard.lock() < began {
                            self.reset(link, turn);
                        }
                        if r.is_ok() { r } else { first.await }
                    }
                }
            }
        };
        if r.is_ok() {
            let took = began.elapsed().as_millis() as u64;
            self.pace.store((self.pace.load(Relaxed) * 7 + took) / 8, Relaxed);
        }
        r
    }

    async fn fetch_doc(&self, msg: i32, patience: Patience) -> Result<Doc> {
        self.docs.lock().remove(&msg);
        let known = |id| self.docs.lock().get(&id).cloned();
        let ask = async |ids: Vec<i32>| self.messages(&ids, patience).await.map(|_| ());
        match self.lookups.one(msg, patience, || self.top.load(Relaxed), known, ask).await? {
            Some(d) => Ok(d),
            None => Err(Error::Odd(format!("message {msg} is no longer in the channel"))),
        }
    }

    pub async fn delete(&self, ids: &[i32]) -> Result<()> {
        for ids in ids.chunks(100) {
            self.ask(&f::channels::DeleteMessages { channel: self.input_channel()?, id: ids.to_vec() }, Patience::Endless).await?;
            let mut docs = self.docs.lock();
            ids.iter().for_each(|i| {
                docs.remove(i);
            });
        }
        Ok(())
    }

    pub async fn pin(&self, id: i32, on: bool) -> Result<()> {
        let req = f::messages::UpdatePinnedMessage { silent: true, unpin: !on, pm_oneside: false, peer: self.peer()?, id };
        match self.ask(&req, Patience::Endless).await {
            // Telegram posts a notice about it, which only clutters the channel.
            Ok(u) => match Tg::sent(u).into_iter().find(|n| *n != id) {
                Some(notice) => self.delete(&[notice]).await,
                _ => Ok(()),
            },
            Err(Error::Rpc(e)) if e.is("CHAT_NOT_MODIFIED") => Ok(()),
            Err(e) => Err(e),
        }
    }

    pub fn close(&self) {
        self.closing.store(true, Relaxed);
        for l in self.movers.iter().chain([&self.main]) {
            l.live.lock().pool.quit();
        }
    }
}

fn aligned_len(len: usize) -> i32 {
    (len.div_ceil(4096) * 4096) as i32
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::join_all;
    use tl::{Deserializable, Serializable};

    fn message(media: e::MessageMedia, passed_on: Option<i32>) -> Message {
        // Most of what a message can have isn't there; that's how it comes.
        let from = e::Peer::from(t::PeerChannel { channel_id: 1 });
        let b = [vec![0; 8], 7i32.to_bytes(), from.to_bytes(), 2000i32.to_bytes(), String::new().to_bytes()].concat();
        let mut m = t::Message::from_bytes(&b).unwrap();
        m.media = Some(media);
        m.fwd_from = passed_on.map(|date| t::MessageFwdHeader { imported: false, saved_out: false, from_id: None, from_name: None, date, channel_post: None, post_author: None, saved_from_peer: None, saved_from_msg_id: None, saved_from_id: None, saved_from_name: None, saved_date: None, psa_type: None }.into());
        Tg::message(m.into()).unwrap()
    }
    fn size(kind: &str, w: i32, h: i32, size: i32) -> e::PhotoSize {
        t::PhotoSize { r#type: kind.into(), w, h, size }.into()
    }

    #[tokio::test]
    async fn many_lookups_are_few_questions() {
        let (l, docs, asked) = (Lookups::default(), Mutex::new(HashMap::new()), Mutex::new(vec![]));
        // 70 is gone from the channel, and nothing above 300 was seen yet.
        let find = async |id| {
            let ask = async |ids: Vec<i32>| {
                tokio::time::sleep(Duration::from_millis(20)).await;
                docs.lock().extend(ids.iter().filter(|n| **n != 70).map(|n| (*n, *n)));
                asked.lock().push(ids);
                Ok(())
            };
            l.one(id, Patience::Endless, || 300, |n| docs.lock().get(&n).copied(), ask).await.unwrap()
        };
        let got = join_all((0..45).map(|n| find(300 - n)).collect()).await;
        assert_eq!(got, (0..45).map(|n| Some(300 - n)).collect::<Vec<_>>());
        assert!(asked.lock().len() <= 2, "{:?}", asked.lock());
        // Far apart, they still go together.
        asked.lock().clear();
        assert_eq!(join_all([5, 70, 120, 180].map(&find).into()).await, [Some(5), None, Some(120), Some(180)]);
        assert!(asked.lock().len() <= 2, "{:?}", asked.lock());
        assert!(asked.lock().iter().all(|a| a.len() <= TOGETHER && a.iter().all(|n| (1..=300).contains(n))));

        // Nobody waits longer than they want to because of somebody else.
        let _turn = l.turn.lock().await;
        let r = l.one(9, Patience::For(Duration::from_millis(30)), || 300, |_| None::<i32>, async |_| Ok(())).await;
        assert!(matches!(r, Err(Error::Offline(_))));
    }

    #[test]
    fn whats_passed_on_is_understood() {
        let sizes = vec![t::PhotoStrippedSize { r#type: "i".into(), bytes: vec![1; 40] }.into(), size("m", 320, 240, 20_000), size("x", 800, 600, 90_000), t::PhotoSizeProgressive { r#type: "y".into(), w: 1280, h: 960, sizes: vec![10_000, 50_000, 200_000] }.into()];
        let p = t::Photo { has_stickers: false, id: 5, access_hash: 6, file_reference: vec![1], date: 1000, sizes, video_sizes: None, dc_id: 4 };
        let m = message(t::MessageMediaPhoto { spoiler: false, live_photo: false, photo: Some(p.into()), ttl_seconds: None, video: None }.into(), Some(1000));
        let d = m.doc.unwrap();
        assert_eq!((m.date, d.size, d.name.as_str(), d.mime.as_str(), d.dc), (1_000_000, 200_000, "", "image/jpeg", 4));
        assert_eq!(d.facts, Facts { width: 1280, height: 960, length: 0 });
        // The largest of them is the file, and one that's large enough the preview.
        for (preview, want) in [(false, "y"), (true, "x")] {
            let e::InputFileLocation::InputPhotoFileLocation(l) = d.place(preview) else { panic!("not a photo") };
            assert_eq!((l.id, l.access_hash, l.thumb_size.as_str()), (5, 6, want));
        }

        let attributes = vec![t::DocumentAttributeVideo { round_message: false, supports_streaming: true, nosound: false, duration: 12.5, w: 1920, h: 1080, preload_prefix_size: None, video_start_ts: None, video_codec: None }.into(), t::DocumentAttributeFilename { file_name: "a.mp4".into() }.into()];
        // Larger than anything a bot could send.
        let doc = t::Document { id: 8, access_hash: 9, file_reference: vec![2], date: 1000, mime_type: "video/mp4".into(), size: 3 << 30, thumbs: Some(vec![size("m", 320, 180, 9000)]), video_thumbs: None, dc_id: 2, attributes };
        let media = |d: t::Document| t::MessageMediaDocument { nopremium: false, spoiler: false, video: true, round: false, voice: false, document: Some(d.into()), alt_documents: None, video_cover: None, video_timestamp: None, ttl_seconds: None }.into();
        let m = message(media(doc.clone()), None);
        let d = m.doc.unwrap();
        assert_eq!((m.date, d.size, d.name.as_str(), d.sticker), (2_000_000, 3 << 30, "a.mp4", false));
        assert_eq!(d.facts, Facts { width: 1920, height: 1080, length: 12_500 });
        for (preview, want) in [(false, ""), (true, "m")] {
            let e::InputFileLocation::InputDocumentFileLocation(l) = d.place(preview) else { panic!("not a document") };
            assert_eq!((l.id, l.access_hash, l.thumb_size.as_str()), (8, 9, want));
        }
        // Without a preview, and one without anything to call it by.
        let d = message(media(t::Document { thumbs: None, attributes: vec![], ..doc }), None).doc.unwrap();
        assert!(d.thumb.is_none() && d.name.is_empty());
    }
}
