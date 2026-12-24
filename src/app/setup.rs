//! The first launch: from nothing to a shelf that works.

use super::files::check;
use super::guide::{self, Flow};
use super::theme::*;
use super::widgets::*;
use super::{Msg, Opened, Post, nice, open_outside};
use crate::account::{self, Account, Shelf};
use crate::crypto::RecoveryKey;
use crate::engine::{Fit, fits};
use crate::home::{Look, Home, Secrets, Settings};
use crate::remote::Remote;
use crate::tg::{Channel, Creds, Error, Patience, Tg, Trouble};
use eframe::egui::{self, Align2, Id as EId, Key, Rect, Sense, Stroke, Ui, pos2, vec2};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use tokio::task::AbortHandle;
use zeroize::{Zeroize, Zeroizing};

/// What a check found out.
pub enum News {
    Api(u32, Result<(), String>),
    Bot(u32, Result<Arc<Tg>, String>),
    Channel(u32, Result<(Channel, bool), String>),
    Key(u32, Result<Fit, String>),
    Saved(Result<PathBuf, String>),
    Done(Result<Box<(Opened, Settings)>, String>),
    SignedUp(u32, Result<Account, String>),
    /// Logged in; and the bot and channel, or what's wrong with them.
    LoggedIn(u32, Result<Box<(Account, Shelf, Reached)>, String>),
}

/// How far a login got with Telegram.
pub enum Reached {
    All(Arc<Tg>, Channel, bool),
    /// The bot works but isn't in the channel.
    Bot(Arc<Tg>),
    /// The token is no longer good.
    Nothing,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Way {
    /// Never seen it before: everything explained.
    First,
    New,
    /// There's a shelf already.
    Back,
    /// And an account that knows how to open it.
    Login,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Page {
    Hello,
    Login,
    Account,
    How,
    Risks,
    Needs,
    Api,
    Bot,
    Channel,
    Key,
    Look,
    Pc,
    Ready,
}

impl Page {
    fn name(self) -> &'static str {
        match self {
            Page::Hello => "Welcome",
            Page::How => "How it works",
            Page::Risks => "Good to know first",
            Page::Needs => "What you need",
            Page::Login => "Log in",
            Page::Account => "Account",
            Page::Api => "API ID and hash",
            Page::Bot => "Your bot",
            Page::Channel => "Your channel",
            Page::Key => "Recovery key",
            Page::Look => "Look",
            Page::Pc => "This computer",
            Page::Ready => "Using it",
        }
    }
}

pub struct Setup {
    way: Way,
    page: Page,
    /// The farthest page reached.
    been: usize,
    agreed: bool,
    id: String,
    hash: String,
    token: String,
    link: String,
    /// The answers that were found good, for these entries.
    api_ok: Option<(i32, String)>,
    tg: Option<Arc<Tg>>,
    channel: Option<Channel>,
    /// The channel holds a shelf already.
    taken: bool,
    key: RecoveryKey,
    kept: String,
    typed: String,
    key_ok: bool,
    copied: bool,
    folder: PathBuf,
    folder_on: bool,
    menu: bool,
    look: Look,
    pub light: bool,
    /// What the account knew of the settings.
    shared: Option<crate::home::Shared>,
    cache: String,
    tray: bool,
    autostart: bool,
    /// Something's being checked, and which try it is.
    busy: bool,
    turn: u32,
    problem: Option<String>,
    said: Option<String>,
    listening: Option<AbortHandle>,
    /// On coming back: the channel from last time.
    known: Option<i64>,
    lost: bool,
    fresh: bool,
    was_wrong: bool,
    /// Opening downloaded parts without a bot.
    unlocking: bool,
    account: Option<Account>,
    name: String,
    pass: String,
    pass2: String,
}

impl Drop for Setup {
    fn drop(&mut self) {
        if let Some(l) = self.listening.take() {
            l.abort();
        }
    }
}

fn blame(e: &Error) -> String {
    match e {
        Error::Offline(w) if w.contains("pause") => {
            let secs: u64 = w.split_whitespace().find_map(|w| w.parse().ok()).unwrap_or(60);
            format!("Telegram wants a break after so many tries. Wait {}, then press the button again.", super::show::wait(secs))
        }
        Error::Offline(_) => "Telegram can't be reached. Check your connection, then try again.".into(),
        e => e.to_string(),
    }
}

/// Takes the token out of BotFather's whole answer, if that was pasted.
fn token_in(s: &str) -> Option<String> {
    s.split(|c: char| c.is_whitespace() || c == '`').find_map(|w| {
        let (a, b) = w.split_once(':')?;
        (a.len() >= 6 && a.bytes().all(|b| b.is_ascii_digit()) && b.len() >= 30 && b.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')).then(|| w.to_string())
    })
}

/// The channel's number out of a link to a message in it.
fn channel_in(s: &str) -> Option<i64> {
    let s = s.trim();
    if let Some(r) = s.split("/c/").nth(1) {
        return r.split(['/', '?']).next()?.parse().ok().filter(|n| *n > 0);
    }
    // The way bots write it.
    let n: i64 = s.strip_prefix("-100").unwrap_or(s).parse().ok()?;
    (n > 0).then_some(n)
}

impl Setup {
    pub fn new(set: &Settings) -> Setup {
        // To look at a page without all that comes before it.
        #[cfg(debug_assertions)]
        let page = if std::env::var_os("TELESHELF_LOOK_PAGE").is_some_and(|p| p == "pc") { Page::Pc } else if std::env::var_os("TELESHELF_LOOK_PAGE").is_some_and(|p| p == "account") { Page::Account } else if std::env::var_os("TELESHELF_LOOK_PAGE").is_some() { Page::Look } else { Page::Hello };
        #[cfg(not(debug_assertions))]
        let page = Page::Hello;
        Setup {
            way: Way::First,
            page,
            been: 0,
            agreed: false,
            id: String::new(),
            hash: String::new(),
            token: String::new(),
            link: String::new(),
            api_ok: None,
            tg: None,
            channel: None,
            taken: false,
            key: RecoveryKey::new_random(),
            kept: String::new(),
            typed: String::new(),
            key_ok: false,
            copied: false,
            folder: set.folder.clone(),
            folder_on: set.folder_on,
            menu: set.menu,
            look: set.look,
            light: set.light,
            shared: None,
            cache: format!("{}", set.limits.cache / 1_000_000_000),
            tray: set.tray,
            autostart: set.autostart,
            busy: false,
            turn: 0,
            problem: None,
            said: None,
            listening: None,
            known: (set.channel != 0).then_some(set.channel),
            lost: false,
            fresh: true, was_wrong: false,
            unlocking: false,
            account: None,
            name: String::new(),
            pass: String::new(),
            pass2: String::new(),
        }
    }

    /// It was set up, but the secrets are gone.
    pub fn begin_again(&mut self) {
        self.lost = true;
        self.way = Way::Back;
        self.page = Page::Api;
    }

    /// For tests: which page it is, and how things stand on it.
    #[cfg(debug_assertions)]
    pub fn place(&self) -> String {
        format!("{:?} {} {} {}", self.page, if self.busy { "busy" } else { "idle" }, if self.channel.is_some() { "found" } else { "" }, self.problem.as_deref().unwrap_or("fine")) + &self.end()
    }

    /// For the test script, which has to type it.
    #[cfg(debug_assertions)]
    fn end(&self) -> String {
        if self.page == Page::Key && self.way != Way::Back { format!(" end={}", &self.key.text()[30..]) } else { String::new() }
    }

    pub fn parts_done(&mut self, s: String) {
        self.unlocking = false;
        self.problem = None;
        self.said = Some(s);
    }

    pub fn folder(&mut self, p: PathBuf) {
        self.folder = p;
    }

    fn pages(&self) -> &'static [Page] {
        match self.way {
            Way::First => &[Page::How, Page::Risks, Page::Needs, Page::Api, Page::Bot, Page::Channel, Page::Key, Page::Account, Page::Look, Page::Pc, Page::Ready],
            Way::Login => &[Page::Login, Page::Look, Page::Pc],
            _ => &[Page::Api, Page::Bot, Page::Channel, Page::Key, Page::Account, Page::Look, Page::Pc],
        }
    }
    fn at(&self) -> usize {
        self.pages().iter().position(|p| *p == self.page).unwrap_or(0)
    }
    fn go(&mut self, p: Page) {
        self.page = p;
        self.been = self.been.max(self.at());
        self.problem = None;
        self.said = None;
        self.busy = false;
        self.turn += 1;
        self.fresh = true;
    }
    fn start(&mut self, w: Way) {
        self.way = w;
        self.been = 0;
        self.go(self.pages()[0]);
    }
    fn next(&mut self) {
        let n = self.at() + 1;
        if let Some(p) = self.pages().get(n) {
            self.go(*p);
        }
    }
    /// What was found out later rests on what's been changed now.
    fn changed(&mut self, from: Page) {
        self.problem = None;
        self.turn += 1;
        self.busy = false;
        self.been = self.at();
        if from == Page::Api {
            self.api_ok = None;
        }
        if matches!(from, Page::Api | Page::Bot)
            && let Some(tg) = self.tg.take()
        {
            tg.close();
        }
        if from != Page::Key {
            self.forget_channel();
        }
        self.key_ok = false;
    }
    fn forget_channel(&mut self) {
        if let Some(l) = self.listening.take() {
            l.abort();
        }
        self.channel = None;
        self.taken = false;
    }

    /// Takes in what a check found; the shelf, once it's done.
    pub fn news(&mut self, n: News, set: &mut Settings) -> Option<Opened> {
        match n {
            News::Api(turn, r) if turn == self.turn => {
                self.busy = false;
                match r {
                    Ok(()) => {
                        self.api_ok = Some((self.id.trim().parse().unwrap_or(0), self.hash.trim().to_string()));
                        self.next();
                    }
                    Err(e) => self.problem = Some(e),
                }
            }
            News::Bot(turn, r) if turn == self.turn => {
                self.busy = false;
                match r {
                    Ok(tg) => {
                        self.tg = Some(tg);
                        self.next();
                    }
                    Err(e) => self.problem = Some(e),
                }
            }
            // The one being listened to outlives other checks.
            News::Channel(turn, r) if turn == self.turn || self.page == Page::Channel => {
                self.busy = false;
                match r {
                    Ok((c, taken)) => {
                        self.channel = Some(c);
                        self.taken = taken;
                        self.problem = None;
                        if let Some(l) = self.listening.take() {
                            l.abort();
                        }
                    }
                    Err(e) => self.problem = Some(e),
                }
            }
            News::Key(turn, r) if turn == self.turn => {
                self.busy = false;
                match r {
                    Ok(Fit::Yes) => {
                        self.key_ok = true;
                        self.next();
                    }
                    Ok(Fit::No) => self.problem = Some("This key is complete, but it belongs to another shelf. The files in this channel were locked with a different one.".into()),
                    Ok(Fit::Nothing) => self.problem = Some("There's no shelf in this channel. Go back and check that it's the right one.".into()),
                    Err(e) => self.problem = Some(e),
                }
            }
            News::Saved(Ok(p)) => {
                self.said = Some(format!("Saved to {}. Move it somewhere off this computer.", nice(&p)));
                self.copied = true;
            }
            News::Saved(Err(e)) => self.problem = Some(format!("It couldn't be saved: {e}")),
            News::Done(r) => {
                self.busy = false;
                match r {
                    Ok(b) => {
                        *set = b.1;
                        return Some(b.0);
                    }
                    Err(e) => self.problem = Some(e),
                }
            }
            News::SignedUp(turn, r) if turn == self.turn => {
                self.busy = false;
                match r {
                    Ok(a) => {
                        self.account = Some(a);
                        self.next();
                    }
                    Err(e) => self.problem = Some(e),
                }
            }
            News::LoggedIn(turn, r) if turn == self.turn => {
                self.busy = false;
                match r {
                    Ok(b) => self.logged_in(b.0, b.1, b.2),
                    Err(e) => self.problem = Some(e),
                }
            }
            _ => {}
        }
        None
    }

    fn logged_in(&mut self, a: Account, s: Shelf, to: Reached) {
        self.account = Some(a);
        self.pass.zeroize();
        self.pass2.zeroize();
        self.id = s.api_id.to_string();
        self.hash = s.api_hash.clone();
        self.token = s.bot_token.clone();
        self.api_ok = Some((s.api_id, s.api_hash.clone()));
        self.known = Some(s.channel);
        self.typed = s.key.clone();
        if let Some(x) = &s.set {
            let mut set = Settings::default();
            set.take(x);
            (self.look, self.light) = (set.look, set.light);
        }
        self.shared = s.set.clone();
        if let Some(k) = RecoveryKey::parse(&s.key) {
            self.key = k;
        }
        match to {
            Reached::All(tg, c, _) => {
                self.tg = Some(tg);
                self.channel = Some(c);
                self.taken = true;
                self.key_ok = true;
                self.next();
            }
            // The rest by hand, with what's known filled in. It's saved in the
            // account at the end.
            Reached::Bot(tg) => {
                self.way = Way::Back;
                self.tg = Some(tg);
                self.go(Page::Channel);
                self.problem = Some(format!("You're logged in, but the bot isn't an admin of {} any more. Add it again.", if s.title.is_empty() { "your channel" } else { &s.title }));
            }
            Reached::Nothing => {
                self.way = Way::Back;
                self.token.clear();
                self.go(Page::Bot);
                self.problem = Some("You're logged in, but the bot saved in your account doesn't work any more. Enter its new token, or make a new bot. Your account remembers it from then on.".into());
            }
        }
    }

    /// Puts what an account knows to use.
    fn log_in(&mut self, rt: &tokio::runtime::Handle, post: &Post, forgot: bool) {
        let name = match account::good_name(&self.name) {
            Ok(n) => n,
            Err(e) => return self.problem = Some(e.into()),
        };
        let key = if forgot {
            let Some(k) = RecoveryKey::parse(&self.typed) else { return self.problem = Some("There's a mistake in the recovery key. It has 28 letters and digits.".into()) };
            if let Err(e) = account::good_password(&name, &self.pass2) {
                return self.problem = Some(e.into());
            }
            Some(k)
        } else {
            None
        };
        let pass = Zeroizing::new(if forgot { self.pass2.clone() } else { self.pass.clone() });
        self.run(rt, post, |turn| async move {
            let r = tokio::task::spawn_blocking(move || match key {
                Some(k) => Account::reset(&name, &k, &pass),
                None => Account::log_in(&name, &pass),
            })
            .await
            .unwrap_or(Err(account::Oops::Server));
            let (a, s) = match r {
                Ok(r) => r,
                Err(account::Oops::Wrong) if forgot => return News::LoggedIn(turn, Err("There's no account with this username and recovery key.".into())),
                Err(e) => return News::LoggedIn(turn, Err(e.to_string())),
            };
            News::LoggedIn(turn, reach(&s).await.map(|to| Box::new((a, s, to))))
        });
    }

    fn sign_up(&mut self, rt: &tokio::runtime::Handle, post: &Post) {
        if self.account.is_some() {
            return self.next();
        }
        let name = match account::good_name(&self.name) {
            Ok(n) => n,
            Err(e) => return self.problem = Some(e.into()),
        };
        if let Err(e) = account::good_password(&name, &self.pass) {
            return self.problem = Some(e.into());
        }
        if self.pass != self.pass2 {
            return self.problem = Some("The two passwords aren't the same.".into());
        }
        let (Some((api_id, api_hash)), Some(c)) = (self.api_ok.clone(), self.channel.clone()) else { return self.go(Page::Api) };
        let s = Shelf::new(&Secrets { api_id, api_hash, bot_token: self.token.clone(), key: self.key.bytes(), account: None, lock: None }, c.id, &c.title, None);
        let pass = Zeroizing::new(self.pass.clone());
        self.run(rt, post, |turn| async move {
            let r = tokio::task::spawn_blocking(move || Account::sign_up(&name, &pass, &s)).await.unwrap_or(Err(account::Oops::Server));
            News::SignedUp(turn, r.map_err(|e| e.to_string()))
        });
    }

    // ---- checking ----

    /// Starts a check; its answer only counts if nothing's changed since.
    fn run<F>(&mut self, rt: &tokio::runtime::Handle, post: &Post, f: impl FnOnce(u32) -> F) -> AbortHandle
    where
        F: Future<Output = News> + Send + 'static,
    {
        self.turn += 1;
        self.busy = true;
        self.problem = None;
        let post = post.clone();
        let f = f(self.turn);
        rt.spawn(async move { post.send(Msg::Setup(f.await)) }).abort_handle()
    }

    fn check_api(&mut self, rt: &tokio::runtime::Handle, post: &Post) {
        let (id, hash) = (self.id.trim().to_string(), self.hash.trim().to_lowercase());
        let Some(id) = id.parse::<i32>().ok().filter(|n| *n > 0) else {
            self.problem = Some("The API ID is a number, usually with 7 or 8 digits.".into());
            return;
        };
        if hash.len() != 32 || !hash.bytes().all(|b| b.is_ascii_hexdigit()) {
            self.problem = Some(format!("The API hash has 32 letters and digits. {}", if hash.is_empty() { "It's still empty.".into() } else { format!("This one has {}.", hash.chars().count()) }));
            return;
        }
        self.hash = hash.clone();
        if self.api_ok.as_ref() == Some(&(id, hash.clone())) {
            return self.next();
        }
        self.run(rt, post, |turn| async move {
            let tg = Tg::new(Creds { api_id: id, api_hash: hash, bot_token: String::new() }, None);
            let r = tg.check_api().await;
            tg.close();
            News::Api(turn, r.map_err(|e| if matches!(e, Error::Trouble(Trouble::BadApi)) { "Telegram doesn't know this pair. Copy both again, without spaces, and make sure they weren't swapped.".into() } else { blame(&e) }))
        });
    }

    fn check_bot(&mut self, rt: &tokio::runtime::Handle, post: &Post) {
        if self.tg.is_some() {
            return self.next();
        }
        let Some(token) = token_in(&self.token) else {
            self.problem = Some("That isn't a complete token. It's a number, a colon and 35 letters, all in one piece.".into());
            return;
        };
        self.token = token.clone();
        let Some((api_id, api_hash)) = self.api_ok.clone() else { return self.go(Page::Api) };
        self.run(rt, post, |turn| async move {
            let tg = Tg::new(Creds { api_id, api_hash, bot_token: token }, None);
            let r = tg.connect(Patience::For(Duration::from_secs(30))).await;
            News::Bot(
                turn,
                match r {
                    Ok(()) => Ok(tg),
                    Err(e) => {
                        tg.close();
                        Err(if matches!(e, Error::Trouble(Trouble::BadBot)) { "Telegram doesn't know this token. Copy it again from BotFather's message.".into() } else { blame(&e) })
                    }
                },
            )
        });
    }

    /// Waits for the bot to be added somewhere, then until it may do its work.
    fn listen(&mut self, rt: &tokio::runtime::Handle, post: &Post) {
        if self.listening.as_ref().is_some_and(|l| !l.is_finished()) || self.channel.is_some() {
            return;
        }
        let Some(tg) = self.tg.clone() else { return };
        let (turn, post, known) = (self.turn, post.clone(), self.known);
        let h = rt.spawn(async move {
            // The channel from last time, if the bot is still in it.
            if let Some(id) = known
                && let Ok(r) = look(&tg, id).await
            {
                return post.send(Msg::Setup(News::Channel(turn, Ok(r))));
            }
            let mut told = false;
            loop {
                let c = match tg.hear_channel(None).await {
                    Ok(c) => c,
                    Err(_) => {
                        tokio::time::sleep(Duration::from_secs(5)).await;
                        continue;
                    }
                };
                for _ in 0..60 {
                    match look(&tg, c.id).await {
                        Ok(r) => return post.send(Msg::Setup(News::Channel(turn, Ok(r)))),
                        Err(Error::Trouble(Trouble::NoRights)) => {
                            if !told {
                                told = true;
                                post.send(Msg::Setup(News::Channel(turn, Err(no_rights(&c.title)))));
                            }
                            tokio::time::sleep(Duration::from_secs(4)).await;
                        }
                        Err(_) => break,
                    }
                }
            }
        });
        self.listening = Some(h.abort_handle());
    }

    fn check_link(&mut self, rt: &tokio::runtime::Handle, post: &Post) {
        let Some(id) = channel_in(&self.link) else {
            self.problem = Some("That isn't a link to a message in a private channel. It should look like https://t.me/c/1234567890/5.".into());
            return;
        };
        let Some(tg) = self.tg.clone() else { return };
        self.run(rt, post, |turn| async move {
            News::Channel(
                turn,
                look(&tg, id).await.map_err(|e| match e {
                    Error::Trouble(Trouble::NoRights) => no_rights("the channel"),
                    Error::Trouble(Trouble::NoChannel) => format!("@{} isn't in that channel yet. Add it as an admin first.", tg.me.lock()),
                    e => blame(&e),
                }),
            )
        });
    }

    fn check_key(&mut self, rt: &tokio::runtime::Handle, post: &Post) {
        if self.way != Way::Back {
            let end = self.key.text();
            let end = &end[end.len() - 4..];
            // The same slips are forgiven as when reading a whole key.
            let same = |c: char| match c.to_ascii_uppercase() {
                'O' => '0',
                'I' | 'L' => '1',
                c => c,
            };
            if self.kept.trim().chars().map(same).eq(end.chars()) {
                self.key_ok = true;
                self.next();
            } else {
                self.problem = Some("Those aren't the last four letters of the key above.".into());
            }
            return;
        }
        let Some(k) = RecoveryKey::parse(&self.typed) else {
            let n = self.typed.chars().filter(|c| c.is_ascii_alphanumeric()).count();
            self.problem = Some(if n == 28 { "There's a typing mistake somewhere in it.".into() } else { format!("The key has 28 letters and digits, this has {n}.") });
            return;
        };
        self.key = k.clone();
        let (Some(tg), Some(_)) = (self.tg.clone(), &self.channel) else { return self.go(Page::Channel) };
        self.run(rt, post, |turn| async move { News::Key(turn, fits(&Remote::Tg(tg), &k).await.map_err(|e| blame(&e))) });
    }

    fn finish(&mut self, rt: &tokio::runtime::Handle, post: &Post, home: &Home) {
        let (Some((api_id, api_hash)), Some(tg), Some(c)) = (self.api_ok.clone(), self.tg.clone(), self.channel.clone()) else { return self.go(Page::Api) };
        let mut set = home.settings();
        let spare = self.shared.as_ref().map(|s| s.spare.clone()).filter(|s| s.0 != c.id).unwrap_or_default();
        if let Some(s) = &self.shared {
            set.take(s);
        }
        set.channel = c.id;
        set.channel_title = c.title;
        set.bot = tg.me.lock().clone();
        set.folder = self.folder.clone();
        set.folder_on = self.folder_on;
        set.menu = self.menu;
        set.look = self.look;
        set.light = self.light;
        set.tray = self.tray;
        set.autostart = self.autostart;
        if let Ok(n) = self.cache.trim().replace(',', ".").parse::<f64>() {
            set.limits.cache = (n.max(1.0) * 1e9) as u64;
        }
        let secrets = Secrets { api_id, api_hash, bot_token: self.token.clone(), key: self.key.bytes(), account: self.account.clone(), lock: None };
        let home = home.clone();
        self.run(rt, post, |_| async move {
            let r = async {
                home.keep_secrets(&secrets).await?;
                // It may have been entered anew. If it can't be saved now, the
                // shelf opens all the same.
                if let Some(a) = secrets.account.clone() {
                    let s = Shelf::new(&secrets, set.channel, &set.channel_title, Some(set.shared(spare.clone())));
                    let _ = tokio::task::spawn_blocking(move || a.save(&s)).await;
                }
                // The login that's there is used, instead of a new one.
                home.keep_login(&secrets.recovery(), &tg.login());
                tg.close();
                let (engine, tg) = home.open(&set, &secrets)?;
                engine.set_spare((spare.0 != 0).then_some(spare));
                anyhow::Ok(Box::new((Opened { engine, tg, secrets }, set)))
            }
            .await;
            News::Done(r.map_err(|e| format!("The shelf couldn't be set up: {e:#}")))
        });
    }

    // ---- drawing ----

    pub fn draw(&mut self, ui: &mut Ui, full: Rect, t: &Th, rt: &tokio::runtime::Handle, post: &Post, home: &Home) {
        let t = *t;
        ui.painter().rect_filled(full, 0.0, t.page());
        if self.page == Page::Hello {
            return self.hello(ui, full, &t);
        }
        let side = Rect::from_min_max(full.min, pos2(full.left() + if full.width() < 860.0 { 190.0 } else { 232.0 }, full.bottom()));
        self.steps(ui, side, &t);
        let foot = Rect::from_min_max(pos2(side.right(), full.bottom() - 60.0), full.max);
        let body = Rect::from_min_max(side.right_top(), foot.right_top());

        if self.page == Page::Channel {
            self.listen(rt, post);
        }
        let mut c = ui.new_child(egui::UiBuilder::new().max_rect(body));
        c.set_clip_rect(body);
        let mut go = false;
        egui::ScrollArea::vertical().id_salt(("setup", self.page as u8)).auto_shrink(false).show(&mut c, |ui| {
            let w = (body.width() - 56.0).min(620.0);
            let top = ui.min_rect().min;
            let mut f = Flow { cloud: self.look == crate::home::Look::Cloud, folder: self.folder_on, tray: true, x: (top.x + ((body.width() - w) / 2.0).min(64.0)).round(), y: top.y + 30.0, w, t, ui };
            go = self.page(&mut f, rt, post);
            let end = f.y + 20.0;
            ui.allocate_rect(Rect::from_min_max(top, pos2(top.x + 10.0, end)), Sense::hover());
        });
        self.fresh = false;
        self.foot(ui, foot, &t, rt, post, home, go);
        // Something was wrong: right back into the field.
        let wrong = self.problem.is_some();
        self.fresh |= wrong && !self.was_wrong;
        self.was_wrong = wrong;
    }

    /// Two ways on, like anywhere else: start, or log in.
    fn hello(&mut self, ui: &mut Ui, full: Rect, t: &Th) {
        let w = 300.0_f32;
        let c = full.center().x;
        let mut y = (full.center().y - 206.0).max(full.top() + 14.0);
        let p = ui.painter().clone();
        super::logo(ui, Rect::from_center_size(pos2(c, y + 38.0), vec2(76.0, 76.0)));
        text(&p, pos2(c, y + 102.0), Align2::CENTER_CENTER, "Teleshelf", 25.0, W::B, t.ink, 400.0);
        text(&p, pos2(c, y + 130.0), Align2::CENTER_CENTER, "Your files, encrypted, in your own private Telegram channel.", 13.5, W::N, t.sub, 560.0);
        y += 160.0;
        let back = if account::there() { (Way::Login, "Log in", "With your username and password") } else { (Way::Back, "Bring back my files", "With your recovery key") };
        for (n, (way, label, about)) in [(Way::First, "Get started", "New here? Every step is explained, about 10 minutes"), back].into_iter().enumerate() {
            let b = Rect::from_min_size(pos2(c - w / 2.0, y), vec2(w, 42.0));
            if button_at(ui, t, b, label, if n == 0 { Kind::Main } else { Kind::Soft }, true).clicked() {
                self.start(way);
            }
            text(&p, pos2(c, b.bottom() + 13.0), Align2::CENTER_CENTER, about, 12.0, W::N, t.sub, 400.0);
            y += 78.0;
        }
        text(&p, pos2(c, full.bottom() - 18.0), Align2::CENTER_CENTER, "Teleshelf is not made or approved by Telegram.", 12.0, W::N, t.sub, 500.0);
    }

    fn steps(&mut self, ui: &mut Ui, r: Rect, t: &Th) {
        ui.painter().rect_filled(r, 0.0, t.side);
        if !t.dark {
            ui.painter().vline(r.right(), r.y_range(), Stroke::new(1.0, t.line));
        }
        super::logo(ui, Rect::from_min_size(r.min + vec2(16.0, 18.0), vec2(30.0, 30.0)));
        text(ui.painter(), pos2(r.left() + 56.0, r.top() + 33.0), Align2::LEFT_CENTER, "Teleshelf", 16.0, W::B, t.ink, 140.0);
        let at = self.at();
        let mut to = None;
        for (n, p) in self.pages().iter().enumerate() {
            let y = r.top() + 74.0 + n as f32 * 38.0;
            let b = Rect::from_min_size(pos2(r.left() + 8.0, y), vec2(r.width() - 16.0, 34.0));
            let (now, done) = (n == at, n < at || (n <= self.been && n != at));
            let q = ui.interact(b, EId::unique(("step", n)), if done { Sense::click() } else { Sense::hover() });
            named(&q, p.name());
            if now {
                ui.painter().rect_filled(b, 9.0, mix(t.side, t.accent, 0.14));
            } else if done && q.hovered() {
                ui.painter().rect_filled(b, 9.0, mix(t.side, t.ink, 0.05));
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            }
            let c = pos2(b.left() + 20.0, b.center().y);
            if n < at {
                ui.painter().circle_filled(c, 10.5, mix(t.side, t.accent, 0.3));
                check(ui.painter(), c, 5.0, t.link);
            } else {
                ui.painter().circle_filled(c, 10.5, if now { t.button } else { mix(t.side, t.ink, 0.10) });
                text(ui.painter(), c, Align2::CENTER_CENTER, &(n + 1).to_string(), 11.5, W::M, if now { Th::ON } else { t.sub }, 20.0);
            }
            text(ui.painter(), pos2(b.left() + 40.0, b.center().y), Align2::LEFT_CENTER, p.name(), 13.5, if now { W::M } else { W::N }, if now || done { t.ink } else { t.sub }, b.width() - 46.0);
            if q.clicked() {
                to = Some(*p);
            }
        }
        if let Some(p) = to {
            self.go(p);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn foot(&mut self, ui: &mut Ui, r: Rect, t: &Th, rt: &tokio::runtime::Handle, post: &Post, home: &Home, enter: bool) {
        ui.painter().rect_filled(r, 0.0, if t.dark { t.side } else { t.bg });
        ui.painter().hline(r.x_range(), r.top(), Stroke::new(1.0, if t.dark { t.rail } else { t.line }));
        let last = self.at() + 1 == self.pages().len();
        let (label, on) = match self.page {
            Page::Risks => ("I understand, go on", self.agreed),
            Page::Api => (if self.busy { "Checking…" } else { "Check and go on" }, !self.id.trim().is_empty() && !self.hash.trim().is_empty()),
            Page::Bot => (if self.busy { "Checking…" } else { "Check and go on" }, !self.token.trim().is_empty()),
            Page::Login => (if self.busy { "Logging in…" } else { "Log in" }, !self.name.trim().is_empty() && !self.pass.is_empty()),
            Page::Account if self.account.is_none() => (if self.busy { "Signing up…" } else { "Sign up" }, !self.name.trim().is_empty() && !self.pass.is_empty() && !self.pass2.is_empty()),
            Page::Channel => ("Go on", self.channel.is_some() && (self.way == Way::Back || !self.taken)),
            Page::Key if self.way == Way::Back => (if self.busy { "Checking…" } else { "Check and go on" }, !self.typed.trim().is_empty()),
            Page::Key => ("Go on", !self.kept.trim().is_empty()),
            _ if last => (if self.busy { "Opening…" } else { "Open my shelf" }, true),
            _ => ("Go on", true),
        };
        let w = wide(ui, label).max(120.0);
        let b = Rect::from_min_size(pos2(r.right() - 20.0 - w, r.center().y - 17.0), vec2(w, 34.0));
        let hit = button_at(ui, t, b, label, Kind::Main, on && !self.busy).clicked();
        if self.page == Page::Account && self.account.is_none() {
            let w = wide(ui, "Not now");
            if button_at(ui, t, Rect::from_min_size(pos2(b.left() - 8.0 - w, b.top()), vec2(w, 34.0)), "Not now", Kind::Link, !self.busy).clicked() {
                return self.next();
            }
        }
        // The introduction can be left out.
        if self.page == Page::How && self.way == Way::First {
            let l = "Skip the introduction";
            let w = wide(ui, l);
            if button_at(ui, t, Rect::from_min_size(pos2(b.left() - 8.0 - w, b.top()), vec2(w, 34.0)), l, Kind::Link, true).clicked() {
                return self.start(Way::New);
            }
        }
        let back = "Back";
        let bw = wide(ui, back);
        if button_at(ui, t, Rect::from_min_size(pos2(r.left() + 16.0, b.top()), vec2(bw, 34.0)), back, Kind::Link, true).clicked() {
            match self.at() {
                0 => self.go(Page::Hello),
                n => self.go(self.pages()[n - 1]),
            }
            return;
        }
        if !(hit || enter && on && !self.busy) {
            return;
        }
        match self.page {
            Page::Api => self.check_api(rt, post),
            Page::Bot => self.check_bot(rt, post),
            Page::Key => self.check_key(rt, post),
            Page::Login => self.log_in(rt, post, false),
            Page::Account => self.sign_up(rt, post),
            _ if last => self.finish(rt, post, home),
            _ => self.next(),
        }
    }

    /// Good or bad news under the fields.
    fn result(&self, f: &mut Flow) {
        let (s, bad) = match (&self.problem, &self.said) {
            (Some(p), _) => (p, true),
            (None, Some(s)) => (s, false),
            _ => return,
        };
        let c = if bad { f.t.danger } else { f.t.link };
        f.card(c.gamma_multiply(0.10), c.gamma_multiply(0.35), |f| {
            if bad {
                icon(f.ui.painter(), Ic::Warn, pos2(f.x + 8.0, f.y + 9.0), 17.0, c);
            } else {
                check(f.ui.painter(), pos2(f.x + 8.0, f.y + 9.0), 7.0, c);
            }
            f.x += 26.0;
            f.w -= 26.0;
            f.words(s, f.t.ink);
        });
    }

    /// One page. True when Enter was pressed in its last field.
    fn page(&mut self, f: &mut Flow, rt: &tokio::runtime::Handle, post: &Post) -> bool {
        let first = self.way == Way::First;
        let mut enter = false;
        match self.page {
            Page::Hello => {}
            Page::Login => {
                f.title("Log in");
                f.para("To open your shelf on this computer. The same username and password work on all your devices.");
                let a = labelled(f, "Username", "login name", &mut self.name, Field { hint: "ann", ..Default::default() });
                let b = labelled(f, "Password", "login password", &mut self.pass, Field { secret: true, ..Default::default() });
                if self.fresh {
                    if self.name.trim().is_empty() { &a } else { &b }.request_focus();
                }
                if a.changed() || b.changed() {
                    self.problem = None;
                }
                enter = pressed(f.ui, &a) || pressed(f.ui, &b);
                self.result(f);
                f.fold("I forgot my password", false, |f| {
                    f.para("Nobody can look it up. With your recovery key you can choose a new one here.");
                    let small = |s: &str| if s.trim().is_empty() { "Username, first field above".to_string() } else { format!("For {}", s.trim()) };
                    f.words(&small(&self.name), f.t.sub);
                    labelled(f, "Recovery key", "login key", &mut self.typed, Field { hint: "XXXX-XXXX-XXXX-XXXX-XXXX-XXXX-XXXX", ..Default::default() });
                    labelled(f, "New password", "login new", &mut self.pass2, Field { secret: true, ..Default::default() });
                    let l = "Set it and log in";
                    let on = !self.busy && !self.name.trim().is_empty() && !self.typed.trim().is_empty() && !self.pass2.is_empty();
                    if button_at(f.ui, &f.t, Rect::from_min_size(pos2(f.x, f.y), vec2(wide(f.ui, l), 34.0)), l, Kind::Soft, on).clicked() {
                        self.log_in(rt, post, true);
                    }
                    f.y += 46.0;
                });
                let l = "No account? Use the recovery key instead";
                if button_at(f.ui, &f.t, Rect::from_min_size(pos2(f.x - 14.0, f.y), vec2(wide(f.ui, l), 30.0)), l, Kind::Link, !self.busy).clicked() {
                    self.start(Way::Back);
                }
                f.y += 40.0;
            }
            Page::Account => {
                f.title("An account, if you like");
                if let Some(a) = &self.account {
                    f.point(Ic::Key, COLOURS[4], &format!("You're logged in as {}", a.name), "On another device, choose **Log in** and enter your username and password. Nothing else is needed.");
                } else {
                    f.para("With an account, another computer or phone only asks for a username and a password, instead of all the codes you've just entered. Everything works without one too, and you can sign up later in the settings.");
                    let a = labelled(f, "Username", "account name", &mut self.name, Field { hint: "ann", ..Default::default() });
                    let b = labelled(f, "Password, 10 letters or more", "account password", &mut self.pass, Field { secret: true, ..Default::default() });
                    let bad = !self.pass2.is_empty() && !self.pass.starts_with(&self.pass2);
                    let c = labelled(f, "The same password again", "account again", &mut self.pass2, Field { secret: true, bad, ..Default::default() });
                    if self.fresh && self.problem.is_none() {
                        a.request_focus();
                    }
                    if a.changed() || b.changed() || c.changed() {
                        self.problem = None;
                    }
                    enter = pressed(f.ui, &a) || pressed(f.ui, &b) || pressed(f.ui, &c);
                    self.result(f);
                }
                account_told(f);
            }
            Page::How => {
                f.title("How Teleshelf works");
                f.para("Telegram lets you keep files in your own channels without a limit on how much. Teleshelf turns such a channel into a shelf that only you can open.");
                guide::how(f);
            }
            Page::Risks => {
                f.title("Good to know before you rely on it");
                f.para("Please read this part. It decides what you should and shouldn't put on the shelf.");
                guide::risks(f);
                f.gap(2.0);
                f.tick_box("I understand, and I'll keep another copy of anything I can't lose.", &mut self.agreed);
            }
            Page::Needs => {
                f.title("What you need");
                f.para("Five things, all free. The next pages go through them one by one.");
                guide::needs(f);
                f.para("Leave this window open while you switch to Telegram and back. If you close it before the end, you start again from the first page.");
            }
            Page::Api => {
                f.title("Your API ID and hash");
                if self.lost {
                    f.words("The keys for your shelf aren't on this computer any more. Your files are still in the channel. Enter everything again to get back in.", f.t.warn);
                }
                f.para("These two codes let an app talk to Telegram. They belong to your account, so don't give them to anyone.");
                let steps = |f: &mut Flow| {
                    if f.step(1, "Open **my.telegram.org** and enter your phone number with the country code, starting with **+**.", Some("Open the page")) {
                        open_outside("https://my.telegram.org/apps");
                    }
                    f.step(2, "Telegram sends you a code. It arrives **in the Telegram app**, in the chat named Telegram, not as an SMS. Enter it on the page.", None);
                    f.step(3, "Choose **API development tools**.", None);
                    f.step(4, "If there's a form, put anything into **App title** and **Short name**, such as My shelf and myshelf42. The short name needs 5 letters or more. Choose **Desktop**, leave the rest empty and press **Create application**.", None);
                    f.step(5, "Copy **App api_id** and **App api_hash** from the page into the fields below.", None);
                };
                if first { steps(f) } else { f.fold("Show me how to get them", false, |f| steps(f)) }
                f.gap(8.0);
                let y = f.y;
                let narrow = 150.0;
                let small = |f: &Flow, x: f32, s: &str| {
                    text(f.ui.painter(), pos2(x + 2.0, y + 8.0), Align2::LEFT_CENTER, s, 12.5, W::M, f.t.sub, 200.0);
                };
                small(f, f.x, "API ID");
                small(f, f.x + narrow + 10.0, "API hash");
                let id = EId::unique("setup api id");
                let a = field(f.ui, &f.t, Rect::from_min_size(pos2(f.x, y + 19.0), vec2(narrow, 36.0)), id, &mut self.id, Field { hint: "12345678", ..Default::default() });
                let b = field(f.ui, &f.t, Rect::from_min_size(pos2(f.x + narrow + 10.0, y + 19.0), vec2(f.w - narrow - 10.0, 36.0)), EId::unique("setup api hash"), &mut self.hash, Field { hint: "32 letters and digits", ..Default::default() });
                if self.fresh {
                    if self.problem.is_some() && !self.id.trim().is_empty() { &b } else { &a }.request_focus();
                }
                f.y = y + 67.0;
                if a.changed() || b.changed() {
                    self.changed(Page::Api);
                }
                enter = pressed(f.ui, &a) || pressed(f.ui, &b);
                self.result(f);
                f.fold("Something doesn't work", false, |f| {
                    f.ask("The page only says ERROR", "That page is known for it. Turn off your VPN and ad blocker, try another browser or your phone, or a different short name. Sometimes only waiting a few hours helps.");
                    f.ask("The code doesn't arrive", "Look in every place where you're signed in to Telegram. It comes as a message from Telegram itself, with a blue tick.");
                    f.ask("There's an app on the page already", "Use it. Each account has only one, and it can serve many programs.");
                });
                if self.way == Way::Back {
                    f.fold("I can't use a bot, but I can download from the channel", false, |f| {
                        f.para("Download the messages of a file in Telegram, all of its parts. With your recovery key alone, Teleshelf can put them together here.");
                        let l = if self.unlocking { "Unlocking…" } else { "Choose parts…" };
                        let w = wide(f.ui, l);
                        field(f.ui, &f.t, Rect::from_min_size(pos2(f.x, f.y), vec2(f.w - w - 8.0, 36.0)), EId::unique("setup parts key"), &mut self.typed, Field { hint: "Recovery key", ..Default::default() });
                        if button_at(f.ui, &f.t, Rect::from_min_size(pos2(f.x + f.w - w, f.y + 1.0), vec2(w, 34.0)), l, Kind::Soft, !self.unlocking && !self.typed.trim().is_empty()).clicked() {
                            match RecoveryKey::parse(&self.typed) {
                                Some(k) => {
                                    self.unlocking = true;
                                    super::prefs::unlock(rt, post.clone(), k);
                                }
                                None => self.problem = Some("There's a mistake in the recovery key. It has 28 letters and digits.".into()),
                            }
                        }
                        f.y += 50.0;
                    });
                }
            }
            Page::Bot => {
                f.title("Your bot");
                f.para("The bot carries your files to the channel and back. Because of it, Teleshelf never signs in as you and can't see your chats.");
                let steps = |f: &mut Flow| {
                    if f.step(1, "Open **@BotFather** in Telegram. It's Telegram's own bot for making bots, and it has a blue tick.", Some("Open BotFather")) {
                        open_outside("https://t.me/BotFather");
                    }
                    f.step(2, "Press **Start** if it's there, then send **/newbot**.", None);
                    f.step(3, "It asks for a name. Anything will do, such as My shelf.", None);
                    f.step(4, "Then it asks for a username. It must be one that nobody has, and end in **bot**, such as sams_shelf_42_bot.", None);
                    f.step(5, "It answers with a **token**: a number, a colon and a row of letters. Copy it, or the whole message, into the field below.", None);
                };
                if first { steps(f) } else { f.fold("Show me how to make one", false, |f| steps(f)) }
                text(f.ui.painter(), pos2(f.x + 2.0, f.y + 8.0), Align2::LEFT_CENTER, "Bot token", 12.5, W::M, f.t.sub, 200.0);
                let q = field(f.ui, &f.t, Rect::from_min_size(pos2(f.x, f.y + 19.0), vec2(f.w, 36.0)), EId::unique("setup token"), &mut self.token, Field { hint: "123456789:AbCd…", ..Default::default() });
                if self.fresh {
                    q.request_focus();
                }
                f.y += 67.0;
                if q.changed() {
                    self.changed(Page::Bot);
                    // Out of the whole message, only the token is wanted.
                    if let Some(t) = token_in(&self.token) {
                        self.token = t;
                    }
                }
                enter = pressed(f.ui, &q);
                self.result(f);
                f.fold("Something doesn't work", false, |f| {
                    f.ask("The username is taken", "Add digits or another word until it's accepted.");
                    f.ask("I can't find the token any more", "Send **/mybots** to BotFather, choose the bot, then **API Token**.");
                    f.ask("Does the bot need any settings?", "No. Leave everything as it is.");
                    f.ask("Somebody else saw the token", "Send **/revoke** to BotFather. It gives you a new one, and the old one stops working.");
                });
            }
            Page::Channel => {
                let me = self.tg.as_ref().map(|t| t.me.lock().clone()).unwrap_or_default();
                let back = self.way == Way::Back;
                f.title(if back { "The channel with your files" } else { "Your private channel" });
                f.para(&if back { format!("Teleshelf finds it as soon as **@{me}** is an admin there.") } else { "This is where the files are kept. Use a new channel that has nothing else in it.".to_string() });
                if self.channel.is_none() {
                    let link = format!("https://t.me/{me}?startchannel&admin=post_messages+edit_messages+delete_messages");
                    let steps = |f: &mut Flow| {
                        let mut n = 1;
                        if !back {
                            f.step(1, "Choose **New Channel** in Telegram. On a computer it's in the menu at the top left, on a phone behind the round button with the pencil.", None);
                            f.step(2, "Give it any name, choose **Private Channel**, and skip adding people.", None);
                            n = 3;
                        }
                        if f.step(n, &format!("Press the button here, choose the channel and confirm. That makes **@{me}** an admin that may post, edit and delete messages."), Some("Add the bot")) {
                            open_outside(&link);
                        }
                        f.step(n + 1, "Teleshelf notices by itself. If nothing happens within a few seconds, write any message in the channel.", None);
                    };
                    steps(f);
                    let (fill, edge) = f.plain();
                    f.card(fill, edge, |f| {
                        let c = pos2(f.x + 10.0, f.y + 9.0);
                        let time = f.ui.input(|i| i.time) as f32;
                        let p = f.ui.painter();
                        p.circle_stroke(c, 7.5, Stroke::new(2.0, f.t.line));
                        let a = time * 4.0;
                        p.add(egui::Shape::line((0..10).map(|i| c + egui::Vec2::angled(a + i as f32 * 0.15) * 7.5).collect(), Stroke::new(2.0, f.t.accent)));
                        f.ui.ctx().request_repaint_after(Duration::from_millis(33));
                        text(f.ui.painter(), pos2(f.x + 28.0, f.y + 9.0), Align2::LEFT_CENTER, "Waiting for the bot to be added…", 13.5, W::N, f.t.ink, f.w - 30.0);
                        f.y += 30.0;
                    });
                } else if let Some(c) = self.channel.clone() {
                    let (fill, edge) = f.plain();
                    f.card(fill, edge, |f| {
                        disc(f.ui.painter(), pos2(f.x + 19.0, f.y + 19.0), 38.0, COLOURS[2], Ic::Cloud);
                        text(f.ui.painter(), pos2(f.x + 50.0, f.y + 10.0), Align2::LEFT_CENTER, &c.title, 14.0, W::M, f.t.ink, f.w - 180.0);
                        text(f.ui.painter(), pos2(f.x + 50.0, f.y + 29.0), Align2::LEFT_CENTER, &format!("@{me} may post, edit and delete here"), 12.5, W::N, f.t.sub, f.w - 180.0);
                        let l = "Use another";
                        let w = wide(f.ui, l);
                        if button_at(f.ui, &f.t, Rect::from_min_size(pos2(f.x + f.w - w, f.y + 4.0), vec2(w, 30.0)), l, Kind::Link, true).clicked() {
                            self.known = None;
                            self.key_ok = false;
                            self.forget_channel();
                        }
                        f.y += 50.0;
                    });
                    if self.taken && !back {
                        let w = f.t.warn;
                        f.card(w.gamma_multiply(0.10), w.gamma_multiply(0.35), |f| {
                            f.words("**There's a shelf in this channel already.** A new one needs a channel of its own. If this one is yours, bring it back instead.", f.t.ink);
                            let l = "Bring it back";
                            let b = Rect::from_min_size(pos2(f.x, f.y), vec2(wide(f.ui, l), 30.0));
                            if button_at(f.ui, &f.t, b, l, Kind::Soft, true).clicked() {
                                self.way = Way::Back;
                                self.been = self.at();
                            }
                            f.y += 42.0;
                        });
                    } else if !self.taken && back {
                        f.words("Teleshelf sees no shelf pinned in here. If this is the right channel, go on: it looks through the messages next.", f.t.warn);
                    }
                }
                self.result(f);
                if self.channel.is_none() {
                    f.fold("It's not found, or I want to enter it myself", false, |f| {
                        f.para("Paste a link to any message in the channel: right-click a message and choose **Copy Message Link**. The bot must be an admin already.");
                        let w = wide(f.ui, "Check").max(80.0);
                        let q = field(f.ui, &f.t, Rect::from_min_size(pos2(f.x, f.y), vec2(f.w - w - 8.0, 36.0)), EId::unique("setup link"), &mut self.link, Field { hint: "https://t.me/c/1234567890/5", ..Default::default() });
                        let hit = button_at(f.ui, &f.t, Rect::from_min_size(pos2(f.x + f.w - w, f.y + 1.0), vec2(w, 34.0)), if self.busy { "Checking…" } else { "Check" }, Kind::Soft, !self.busy && !self.link.trim().is_empty()).clicked();
                        if hit || pressed(f.ui, &q) {
                            self.check_link(rt, post);
                        }
                        f.y += 50.0;
                        f.ask("Adding the bot by hand", &format!("Open the channel's info, then **Administrators**, **Add Administrator**, and search for **@{me}**. It needs the rights to post, edit and delete messages."));
                    });
                }
            }
            Page::Key if self.way == Way::Back => {
                f.title("Your recovery key");
                f.para("The 28 letters and digits you kept when the shelf was made. Small or capital letters, with or without dashes.");
                let q = field(f.ui, &f.t, Rect::from_min_size(pos2(f.x, f.y), vec2(f.w, 42.0)), EId::unique("setup key"), &mut self.typed, Field { hint: "XXXX-XXXX-XXXX-XXXX-XXXX-XXXX-XXXX", size: 15.0, ..Default::default() });
                if self.fresh {
                    q.request_focus();
                }
                f.y += 54.0;
                if q.changed() {
                    self.changed(Page::Key);
                }
                enter = pressed(f.ui, &q);
                self.result(f);
                f.fold("I don't have it", false, |f| {
                    f.ask("Is the shelf still open on another computer?", "There you can see the key under Settings, Your shelf.");
                    f.ask("Otherwise", "The files can't be opened. The key was never sent anywhere, so nobody can look it up. You can still go back and make a new shelf in a new channel.");
                });
            }
            Page::Key => {
                f.title("Your recovery key");
                f.para("This key opens your files on any computer. **Keep it somewhere that isn't this computer:** in a password manager, or on paper.");
                let (fill, edge) = f.plain();
                let key = self.key.text();
                f.card(fill, edge, |f| {
                    f.y += 4.0;
                    text(f.ui.painter(), pos2(f.x + f.w / 2.0, f.y + 16.0), Align2::CENTER_CENTER, &key, if f.w > 470.0 { 18.0 } else { 14.0 }, W::M, f.t.ink, f.w);
                    f.y += 44.0;
                    let (a, b) = ("Copy", "Save as a file…");
                    let (wa, wb) = (wide(f.ui, a) + 10.0, wide(f.ui, b));
                    let x = f.x + (f.w - wa - wb - 8.0) / 2.0;
                    if button_at(f.ui, &f.t, Rect::from_min_size(pos2(x, f.y), vec2(wa, 32.0)), a, Kind::Soft, true).clicked() {
                        f.ui.ctx().copy_text(key.clone());
                        self.said = Some("Copied. Paste it somewhere safe now.".into());
                        self.problem = None;
                        self.copied = true;
                    }
                    if button_at(f.ui, &f.t, Rect::from_min_size(pos2(x + wa + 8.0, f.y), vec2(wb, 32.0)), b, Kind::Soft, true).clicked() {
                        save_key(rt, post.clone(), key.clone(), self.channel.as_ref().map(|c| c.title.clone()).unwrap_or_default());
                    }
                    f.y += 46.0;
                });
                f.point(Ic::Warn, COLOURS[1], "Lose it, and the files are lost with this computer", "Nobody can reset it. Whoever has it can read your files, if they also get into the channel, so don't keep it in a Telegram chat.");
                text(f.ui.painter(), pos2(f.x + 2.0, f.y + 8.0), Align2::LEFT_CENTER, "Once it's safe, type its last four letters", 12.5, W::M, f.t.sub, f.w);
                let q = field(f.ui, &f.t, Rect::from_min_size(pos2(f.x, f.y + 19.0), vec2(130.0, 36.0)), EId::unique("setup kept"), &mut self.kept, Field { hint: "ABCD", ..Default::default() });
                if self.fresh && self.problem.is_some() {
                    q.request_focus();
                }
                f.y += 67.0;
                if q.changed() {
                    self.problem = None;
                }
                enter = pressed(f.ui, &q);
                self.result(f);
            }
            Page::Look => {
                f.title("How should it look?");
                f.para("Both show the same files. You can switch in the settings at any time.");
                let t = f.t;
                f.y += 4.0;
                f.y += super::looks::choose(f.ui, &t, pos2(f.x, f.y), f.w, &mut self.look) + 16.0;
                let mut dark = !self.light;
                text(f.ui.painter(), pos2(f.x + 2.0, f.y + 12.0), Align2::LEFT_CENTER, "Night mode", 13.5, W::M, t.ink, 200.0);
                if switch_at(f.ui, &t, pos2(f.x + 130.0, f.y + 12.0), "Night mode", &mut dark).changed() {
                    self.light = !dark;
                }
                f.y += 30.0;
            }
            Page::Pc => {
                f.title("On this computer");
                f.para("You can change all of this later in the settings.");
                let (fill, edge) = f.plain();
                let t = f.t;
                f.card(fill, edge, |f| {
                    let right = f.x + f.w;
                    let line = |f: &mut Flow, a: &str, b: &str, room: f32| -> f32 {
                        text(f.ui.painter(), pos2(f.x, f.y + 8.0), Align2::LEFT_CENTER, a, 13.5, W::M, t.ink, f.w - room);
                        let g = para(f.ui.painter(), pos2(f.x, f.y + 18.0), b, 12.5, W::N, t.sub, f.w - room);
                        let mid = f.y + (18.0 + g.height()) / 2.0;
                        f.y += 18.0 + g.height() + 12.0;
                        mid
                    };
                    let rule = |f: &mut Flow| {
                        f.ui.painter().hline(f.x..=f.x + f.w, f.y, Stroke::new(1.0, t.line));
                        f.y += 12.0;
                    };
                    let menu = format!("Right-click menu in {}", crate::os::FILE_MANAGER);
                    let y = line(f, "Show the shelf as a folder", "Then every program can open and save files there.", 60.0);
                    switch_at(f.ui, &t, pos2(right, y), "Show the shelf as a folder", &mut self.folder_on);
                    rule(f);
                    if self.folder_on && !crate::mount::there() {
                        let y = line(f, "WinFsp is missing", "Windows needs this small free program for the folder. Install it, then go on here.", 110.0);
                        let w = wide(f.ui, "Get it…");
                        if button_at(f.ui, &t, Rect::from_min_size(pos2(right - w, y - 15.0), vec2(w, 30.0)), "Get it…", Kind::Soft, true).clicked() {
                            super::open_outside(WINFSP);
                        }
                        rule(f);
                    }
                    if self.folder_on {
                        let y = line(f, "Where the folder is", &nice(&self.folder), 110.0);
                        let w = wide(f.ui, "Change…");
                        if button_at(f.ui, &t, Rect::from_min_size(pos2(right - w, y - 15.0), vec2(w, 30.0)), "Change…", Kind::Soft, true).clicked() {
                            let post = post.clone();
                            rt.spawn(async move {
                                if let Some(p) = rfd::AsyncFileDialog::new().set_title("Where should the Teleshelf folder be?").pick_folder().await {
                                    let p = p.path();
                                    let own = p.file_name().is_some_and(|n| n == "Teleshelf");
                                    post.send(Msg::Folder(if own { p.into() } else { p.join("Teleshelf") }));
                                }
                            });
                        }
                        rule(f);
                    }
                    let y = line(f, &menu, "Adds “Copy to Teleshelf once” for files and folders, and “Keep synced with Teleshelf” for folders whose changes should go up too.", 60.0);
                    switch_at(f.ui, &t, pos2(right, y), &menu, &mut self.menu);
                    rule(f);
                    let free = crate::engine::free_at(&self.folder).map(|n| format!(" {} are free now.", super::show::size(n))).unwrap_or_default();
                    let y = line(f, "Room for opened files", &format!("What you open stays here until this is full, then the oldest make way. They're still in the channel.{free}"), 130.0);
                    let unit = text(f.ui.painter(), pos2(right, y), Align2::RIGHT_CENTER, "GB", 13.0, W::N, t.sub, 30.0);
                    let bad = self.cache.trim().replace(',', ".").parse::<f64>().is_err();
                    field(f.ui, &t, Rect::from_min_size(pos2(unit.left() - 78.0, y - 16.0), vec2(70.0, 32.0)), EId::unique("setup cache"), &mut self.cache, Field { bad, ..Default::default() });
                    rule(f);
                    let y = line(f, "Keep running when the window is closed", &format!("So that uploads finish and the folder stays. There's an icon in the {}.", crate::os::PANEL), 60.0);
                    switch_at(f.ui, &t, pos2(right, y), "Keep running when closed", &mut self.tray);
                    rule(f);
                    let y = line(f, "Start when I log in", "Quietly, without opening the window.", 60.0);
                    switch_at(f.ui, &t, pos2(right, y), "Start when I log in", &mut self.autostart);
                });
                f.para("Your codes and the recovery key are kept in the system's password store, not in a file.");
                self.result(f);
            }
            Page::Ready => {
                f.title("You're ready");
                f.para("Everything is connected. This is all you need to know for every day. You find it again in the settings, under Guide.");
                guide::daily(f);
                self.result(f);
            }
        }
        enter
    }
}

/// Where WinFsp is to be had.
pub const WINFSP: &str = "https://winfsp.dev/rel/";

/// What an account is and isn't.
pub fn account_told(f: &mut Flow) {
    f.fold("What's saved, and who can read it?", false, |f| {
        f.ask("What's saved", "The API ID and hash, the bot token, which channel it is, and the recovery key. No files, and no list of them.");
        f.ask("Who can read it", "Only you. It's locked with your password on this computer before it's sent. The server never gets the password.");
        f.ask("If I forget the password", "The recovery key lets you choose a new one. **If both are gone, nobody can open the files on another device,** so keep the key all the same.");
        f.ask("What makes a good password", "It opens all your files, so don't use one you have elsewhere. A few unrelated words in a row are good.");
    });
}

/// A field with its name above it.
fn labelled(f: &mut Flow, name: &str, id: &str, s: &mut String, how: Field) -> egui::Response {
    text(f.ui.painter(), pos2(f.x + 2.0, f.y + 8.0), Align2::LEFT_CENTER, name, 12.5, W::M, f.t.sub, f.w);
    let q = field(f.ui, &f.t, Rect::from_min_size(pos2(f.x, f.y + 19.0), vec2(f.w.min(380.0), 36.0)), EId::unique(("labelled", id)), s, how);
    named(&q, name);
    f.y += 67.0;
    q
}

/// Tries the bot and the channel of an account.
async fn reach(s: &Shelf) -> Result<Reached, String> {
    let tg = Tg::new(Creds { api_id: s.api_id, api_hash: s.api_hash.clone(), bot_token: s.bot_token.clone() }, None);
    #[cfg(debug_assertions)]
    if std::env::var_os("TELESHELF_PRETEND").is_some() {
        return Ok(if s.bot_token.is_empty() { Reached::Nothing } else { Reached::All(tg, Channel { id: s.channel, title: s.title.clone() }, true) });
    }
    let bad = |e: Error| match e {
        Error::Trouble(Trouble::BadBot | Trouble::BadApi) => Ok(Reached::Nothing),
        e => Err(blame(&e)),
    };
    if let Err(e) = tg.connect(Patience::For(Duration::from_secs(30))).await {
        tg.close();
        return bad(e);
    }
    match look(&tg, s.channel).await {
        Ok((c, taken)) => Ok(Reached::All(tg, c, taken)),
        Err(Error::Trouble(Trouble::NoRights | Trouble::NoChannel)) => Ok(Reached::Bot(tg)),
        Err(e) => {
            tg.close();
            bad(e)
        }
    }
}

fn pressed(ui: &Ui, q: &egui::Response) -> bool {
    q.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter))
}

fn no_rights(title: &str) -> String {
    format!("The bot is in “{title}”, but it may not do everything it needs. Open the channel's administrators, choose the bot, and turn on Post, Edit and Delete messages. Teleshelf goes on by itself then.")
}

/// Whether the channel can be used, and whether there's a shelf in it.
async fn look(tg: &Arc<Tg>, id: i64) -> Result<(Channel, bool), Error> {
    let p = Patience::For(Duration::from_secs(25));
    let c = tg.use_channel(id, p).await?;
    let taken = tg.pinned(p).await?.and_then(|m| m.doc).is_some_and(|d| d.name.ends_with(".shelf"));
    Ok((c, taken))
}

fn save_key(rt: &tokio::runtime::Handle, post: Post, key: String, channel: String) {
    rt.spawn(async move {
        let Some(f) = rfd::AsyncFileDialog::new().set_title("Save the recovery key").set_file_name("Teleshelf recovery key.txt").save_file().await else { return };
        let words = format!("Teleshelf recovery key\n\n{key}\n\nIt opens the files in the Telegram channel \"{channel}\".\n\nTo get them back on another computer: install Teleshelf, press \"Log in\", then\n\"Use the recovery key instead\". Make a bot an admin of that channel, and enter\nthis key.\n\nKeep this somewhere safe. Nobody can replace it.\n");
        let p = f.path().to_path_buf();
        let r = crate::home::write_private(&p, words.as_bytes()).map(|_| p).map_err(|e| e.to_string());
        post.send(Msg::Setup(News::Saved(r)));
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_what_was_pasted() {
        let t = "1234567890:AAbbccddeeffgghhiijjkkllmmnnooppqqr";
        assert_eq!(token_in(&format!("Done! Use this token to access the HTTP API:\n{t}\nKeep your token secure")), Some(t.into()));
        assert_eq!(token_in("see https://core.telegram.org/bots"), None);
        assert_eq!(channel_in("https://t.me/c/1234567890/5"), Some(1234567890));
        assert_eq!(channel_in("-1001234567890"), Some(1234567890));
        assert_eq!(channel_in("https://t.me/+abcDEF"), None);
    }
}
