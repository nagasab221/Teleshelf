//! The window.

mod backdrop;
pub mod clip;
mod coming;
mod dialogs;
mod film;
#[cfg(target_os = "linux")]
mod dnd;
mod face;
mod files;
mod frame;
mod front;
mod guide;
mod lock;
mod music;
mod looks;
mod pictures;
mod prefs;
mod renew;
#[cfg(debug_assertions)]
mod script;
mod setup;
pub(crate) mod show;
pub mod theme;
mod tray;
mod viewer;
mod widgets;

use crate::engine::Engine;
use crate::home::{Home, Secrets, Settings};
use crate::model::Id;
use crate::mount::Mount;
use crate::passcode::{Kept, Lock, Sealed};
use crate::single::{Door, Wish};
use crate::tg::Tg;
use crate::os::Shut;
use eframe::egui::{self, Context};
use parking_lot::Mutex;
use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::time::{Duration, Instant, SystemTime};
use theme::Th;

/// The window that's open now, if one is.
type Window = Arc<Mutex<Option<Context>>>;

/// News for the app from everything that isn't the window.
pub enum Msg {
    Wish(Wish),
    Opened(anyhow::Result<Option<Opened>>),
    /// It's there, but the passcode comes first.
    Sealed(Box<Sealed>),
    /// The passcode was right, or something else that counts.
    Unlocked(Result<Box<Secrets>, String>),
    /// A passcode was set, changed or taken off.
    Passcode(Result<Option<Lock>, String>),
    /// Asked for in the panel.
    Lock,
    /// The password store is about to ask for its password.
    Asks,
    Mounted(Result<(Mount, Option<PathBuf>), String>),
    /// Files were chosen, to be added to a folder.
    Picked(Id, Vec<PathBuf>),
    /// A place was chosen for copies.
    SaveTo(PathBuf, Vec<Id>),
    Folder(PathBuf),
    Backup(PathBuf),
    /// To ask whether a folder on the shelf should be synced from now on, and
    /// with which one here.
    SyncFrom(Id, Option<PathBuf>),
    Setup(setup::News),
    Viewed(Id, Option<egui::ColorImage>),
    Checked(Result<Vec<Id>, String>),
    /// All of a file that's to be opened is here.
    Here(Id, Result<(), String>),
    Parts(String),
    Left,
    /// What came of a change to the account, and what to say.
    Account(Result<(Option<crate::account::Account>, String), String>),
    Say(String),
    /// The spare channel took the place of the main one.
    Moved(Settings, Box<Secrets>),
    /// What the account knows of the settings, if anything.
    Shared(Option<crate::home::Shared>),
    /// A picture for behind the files.
    Behind(Option<Vec<u8>>),
    /// A picture of the person's own to be cut out, or why it won't do.
    Face(Result<egui::ColorImage, String>),
    /// A channel was found that could be the spare one.
    Spare(Result<crate::tg::Channel, String>),
    /// What's safe to delete in a folder here.
    Safe(Result<crate::engine::Checked, String>),
    /// The newest version, if it isn't this one.
    Newest(Result<Option<crate::update::New>, String>),
    /// It was put in place, or not.
    Renewed(Result<(), String>),
}

/// A shelf, freshly opened.
pub struct Opened {
    pub engine: Arc<Engine>,
    pub tg: Option<Arc<Tg>>,
    pub secrets: Secrets,
}

#[derive(Clone)]
pub struct Post {
    tx: Sender<Msg>,
    window: Window,
    front: front::Front,
}

impl Post {
    pub fn send(&self, m: Msg) {
        let _ = self.tx.send(m);
        if let Some(c) = self.window.lock().as_ref() {
            c.request_repaint();
        }
    }
    /// The icon in the panel was clicked: the window comes in front, or gets
    /// out of the way if it was there. `token` is the desktop's leave for that.
    fn clicked(&self, token: impl FnOnce() -> Option<String>) {
        let Some(c) = self.window.lock().clone() else { return self.send(Msg::Wish(Wish::Show)) };
        if self.front.in_focus().unwrap_or_else(|| c.input(|i| i.focused && i.viewport().minimized != Some(true))) {
            c.send_viewport_cmd_to(egui::ViewportId::ROOT, egui::ViewportCommand::Minimized(true));
        } else {
            self.bring(token());
        }
    }
    /// The window is wanted in front, or at all.
    fn bring(&self, token: Option<String>) {
        if self.front.raise(token) {
            self.wake();
        } else {
            self.send(Msg::Wish(Wish::Show));
        }
    }
    /// Something that's shown has moved on.
    fn wake(&self) {
        if let Some(c) = self.window.lock().as_ref() {
            c.request_repaint_after(Duration::from_millis(100));
        }
    }
}

struct Shelf {
    engine: Arc<Engine>,
    tg: Option<Arc<Tg>>,
    secrets: Secrets,
    /// The folder, or a hidden one that other programs open files from.
    mount: Option<Mount>,
    /// To be opened as soon as that's there.
    to_open: Vec<Id>,
    /// Not whole here yet, but wanted by another program.
    coming: Vec<coming::Coming>,
    /// Why there's no folder.
    mount_problem: Option<String>,
}

enum Screen {
    Opening,
    /// The password store asks for its password. With how often that was drawn.
    Asking(u8),
    /// The secrets can't be reached.
    Stuck(Stuck),
    Setup(Box<setup::Setup>),
    Main(Box<files::Files>),
}

enum Stuck {
    /// The person can do something about it.
    Shut(Shut),
    Other(String),
}

enum Next {
    Quit,
    Hide,
}

pub struct App {
    home: Home,
    set: Settings,
    t: Th,
    rt: tokio::runtime::Handle,
    post: Post,
    rx: Receiver<Msg>,
    window: Window,
    shelf: Option<Shelf>,
    screen: Screen,
    /// In front of the screen while the passcode is asked for.
    lock: Option<lock::Locked>,
    /// To draw films with, as long as there's a window.
    gfx: Option<film::Gfx>,
    /// When somebody last did something here. By the clock on the wall, so
    /// that the time the computer sleeps counts.
    used: SystemTime,
    next: Option<Next>,
    /// There's a window.
    in_sight: bool,
    /// The person can read what the password store is going to ask for.
    told: Arc<tokio::sync::Notify>,
    /// The window made way for the one of the password store.
    aside: bool,
    tray: Option<tray::Tray>,
    toast: Option<Toast>,
    waiting: Vec<PathBuf>,
    to_back_up: Vec<PathBuf>,
    /// The settings that go along with the account, as they were last seen,
    /// and when changes to them are to be sent there.
    shared: Option<crate::home::Shared>,
    share_at: Option<Instant>,
    renew: renew::Renew,
    music: Option<music::Music>,
    /// A setting is being changed, with the button still held.
    unsaved: bool,
    #[cfg(target_os = "linux")]
    dnd: Option<dnd::Dnd>,
    dnd_tried: bool,
    #[cfg(debug_assertions)]
    script: script::Script,
}

struct Toast {
    text: String,
    until: Instant,
    /// What "Undo" brings back from the trash.
    undo: Vec<Id>,
    /// What "Keep synced" is about: a folder on the shelf, and where it's from.
    copied: Option<(Id, PathBuf)>,
}

/// Runs until it's quit. `hidden` starts with the tray icon only.
pub fn run(home: Home, rt: &tokio::runtime::Runtime, door: Door, wish: Wish, hidden: bool) -> Result<(), String> {
    let (tx, rx) = channel();
    let window: Window = Default::default();
    let post = Post { tx, window: window.clone(), front: Default::default() };
    let p = post.clone();
    door.listen(move |w| p.send(Msg::Wish(w)));
    let set = home.settings();
    let tray = if set.tray || hidden { tray::Tray::start(post.clone(), rt.handle()) } else { None };
    let mut app = App {
        t: theme::of(&set),
        home,
        set,
        rt: rt.handle().clone(),
        post,
        rx,
        window,
        shelf: None,
        screen: Screen::Opening,
        lock: None,
        gfx: None,
        used: SystemTime::now(),
        next: None,
        in_sight: false,
        told: Default::default(),
        aside: false,
        tray,
        toast: None,
        waiting: vec![],
        to_back_up: vec![],
        shared: None,
        share_at: None,
        renew: Default::default(),
        music: None,
        unsaved: false,
        #[cfg(target_os = "linux")]
        dnd: None,
        dnd_tried: false,
        #[cfg(debug_assertions)]
        script: script::Script::load(),
    };
    if app.set.version != crate::update::VERSION {
        let old = std::mem::replace(&mut app.set.version, crate::update::VERSION.into());
        let _ = app.home.save(&app.set);
        if !old.is_empty() {
            app.say(format!("Teleshelf is now version {}", crate::update::VERSION));
        }
    }
    // Without a way back, it can't stay out of sight.
    let mut open = !hidden || app.tray.is_none() || app.set.channel == 0;
    app.in_sight = open;
    app.open_shelf();
    match wish {
        Wish::Add(l) => app.waiting = l,
        Wish::Backup(l) => app.to_back_up = l,
        _ => {}
    }
    let app = Rc::new(RefCell::new(app));
    let mut result = Ok(());
    loop {
        if !open && !app.borrow_mut().wait_hidden() {
            break;
        }
        let shell = Shell(app.clone(), Instant::now());
        let o = options(&app.borrow().set);
        let r = eframe::run_native(
            "teleshelf",
            o,
            Box::new(move |cc| {
                let mut a = shell.0.borrow_mut();
                a.attach(&cc.egui_ctx);
                a.gfx = film::Gfx::new(cc);
                drop(a);
                Ok(Box::new(shell))
            }),
        );
        if let Err(e) = r {
            result = Err(e.to_string());
            break;
        }
        match app.borrow_mut().detach() {
            Next::Quit => break,
            Next::Hide => open = false,
        }
    }
    app.borrow_mut().shut_down(rt);
    result
}

fn options(s: &Settings) -> eframe::NativeOptions {
    let icon = eframe::icon_data::from_png_bytes(include_bytes!("../../assets/teleshelf-256.png")).expect("a good picture");
    let mut o = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default().with_title("Teleshelf").with_app_id("teleshelf").with_icon(icon).with_inner_size([s.size.0, s.size.1]).with_min_inner_size([640.0, 440.0]).with_decorations(false),
        ..Default::default()
    };
    // Waiting for the screen hangs for as long as the window is minimized.
    // Shell::ui keeps the pace instead.
    o.glow_options.vsync = false;
    o
}

const FRAME: Duration = Duration::from_micros(6900);

/// One opening of the window; the [`App`] outlives it.
struct Shell(Rc<RefCell<App>>, Instant);

impl eframe::App for Shell {
    fn raw_input_hook(&mut self, ctx: &Context, raw: &mut egui::RawInput) {
        frame::let_go(ctx, raw);
        #[cfg(debug_assertions)]
        self.0.borrow_mut().script.feed(ctx, raw);
    }
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        std::thread::sleep(FRAME.saturating_sub(self.1.elapsed()));
        self.1 = Instant::now();
        let mut a = self.0.borrow_mut();
        if !a.dnd_tried {
            a.dnd_tried = true;
            a.post.front.set(front::Held::of(_frame));
            #[cfg(target_os = "linux")]
            {
                a.dnd = dnd::Dnd::connect(_frame, ui.ctx(), &a.post.front);
            }
        }
        #[cfg(debug_assertions)]
        let began = Instant::now();
        a.draw(ui);
        #[cfg(debug_assertions)]
        a.script.took(began.elapsed());
    }
    fn on_exit(&mut self, _: Option<&eframe::glow::Context>) {
        // While the window's connection is still there, and its OpenGL.
        {
            let mut a = self.0.borrow_mut();
            if let Screen::Main(f) = &mut a.screen {
                f.new_window();
            }
            a.gfx = None;
        }
        self.0.borrow().post.front.set(None);
        #[cfg(target_os = "linux")]
        {
            self.0.borrow_mut().dnd = None;
        }
    }
    fn clear_color(&self, _: &egui::Visuals) -> [f32; 4] {
        self.0.borrow().t.bg.to_normalized_gamma_f32()
    }
}

impl App {
    fn attach(&mut self, ctx: &Context) {
        theme::install(ctx);
        theme::style(ctx, &self.t);
        ctx.options_mut(|o| o.zoom_with_keyboard = true);
        self.next = None;
        (self.in_sight, self.aside) = (true, false);
        self.dnd_tried = false;
        if let Screen::Main(f) = &mut self.screen {
            f.new_window();
        }
        *self.window.lock() = Some(ctx.clone());
    }

    fn detach(&mut self) -> Next {
        *self.window.lock() = None;
        self.in_sight = false;
        #[cfg(target_os = "linux")]
        {
            self.dnd = None;
        }
        self.save();
        self.next.take().unwrap_or(if self.set.tray && self.tray.is_some() && (self.shelf.is_some() || self.lock.is_some() || matches!(self.screen, Screen::Asking(_))) { Next::Hide } else { Next::Quit })
    }

    fn save(&mut self) {
        // Changed here, by the person: that's the newest there is.
        if let (Some(s), Some(old)) = (&self.shelf, &self.shared) {
            let mut new = self.set.shared(s.engine.spare_channel());
            if new != *old {
                self.set.changed = crate::model::now();
                new.changed = self.set.changed;
                self.shared = Some(new);
                self.share_at = Some(Instant::now() + Duration::from_secs(5));
            }
        }
        if let Err(e) = self.home.save(&self.set) {
            self.say(format!("The settings couldn't be saved: {e}"));
        }
    }

    /// Saves the settings in the account, a little after the last change.
    fn share(&mut self) {
        if self.share_at.is_none_or(|a| Instant::now() < a) {
            return;
        }
        self.share_at = None;
        let Some(s) = &self.shelf else { return };
        let Some(a) = s.secrets.account.clone() else { return };
        let l = crate::account::Shelf::new(&s.secrets, self.set.channel, &self.set.channel_title, self.shared.clone());
        // If it doesn't work now, the next start sees that they're newer here.
        self.rt.spawn_blocking(move || a.save(&l));
    }

    /// Asks the account whether another device changed something.
    fn ask_account(&self) {
        let Some(a) = self.shelf.as_ref().and_then(|s| s.secrets.account.clone()) else { return };
        let post = self.post.clone();
        self.rt.spawn_blocking(move || {
            if let Ok(s) = a.look() {
                post.send(Msg::Shared(s.set));
            }
        });
    }

    fn take_shared(&mut self, there: Option<crate::home::Shared>) {
        let Some(s) = &self.shelf else { return };
        match there {
            Some(x) if x.changed > self.set.changed => {
                self.set.take(&x);
                let e = s.engine.clone();
                e.set_limits(self.set.limits.clone());
                e.set_spare((x.spare.0 != 0 && x.spare.0 != self.set.channel).then(|| x.spare.clone()));
                self.shared = Some(self.set.shared(e.spare_channel()));
                self.restyle();
                self.save();
            }
            Some(x) if x.changed == self.set.changed => {}
            _ => self.share_at = Some(Instant::now()),
        }
    }

    /// Puts on the colours that are set.
    fn restyle(&mut self) {
        self.t = theme::of(&self.set);
        if let Some(c) = self.window.lock().as_ref() {
            theme::style(c, &self.t);
            c.request_repaint();
        }
    }

    /// Until the window is wanted again; false to quit.
    fn wait_hidden(&mut self) -> bool {
        loop {
            match self.rx.recv_timeout(Duration::from_secs(2)) {
                Ok(Msg::Wish(Wish::Show)) => return true,
                Ok(Msg::Wish(Wish::Quit)) | Err(RecvTimeoutError::Disconnected) => return false,
                Ok(m @ Msg::Wish(Wish::Add(_) | Wish::Backup(_))) => {
                    self.got(m);
                    return true;
                }
                Ok(m) => self.got(m),
                Err(RecvTimeoutError::Timeout) => {}
            }
            // Something needs the person.
            if matches!(self.screen, Screen::Stuck(_) | Screen::Setup(_)) {
                return true;
            }
            if self.aside && !matches!(self.screen, Screen::Asking(_)) {
                return true;
            }
            if self.renew.restart {
                return false;
            }
            self.lock_if_unused();
            self.update_tray();
            self.share();
            self.renew();
        }
    }

    fn shut_down(&mut self, rt: &tokio::runtime::Runtime) {
        self.music = None;
        crate::single::closing();
        // Everything is on the disk at all times, so whatever hangs in here
        // may be cut off.
        std::thread::spawn(|| {
            std::thread::sleep(Duration::from_secs(20));
            eprintln!("teleshelf: quitting took too long");
            crate::single::again();
            std::process::exit(0);
        });
        if let Some(mut s) = self.shelf.take() {
            // First the folder, so that nobody writes any more.
            let hidden = s.mount.take().is_some() && !self.set.folder_on;
            if hidden {
                Mount::forget(&self.home.hidden_folder());
            }
            // With files under way the list would be old in a moment, and
            // sending it would take long next to them. It's sent the next time.
            let busy = s.engine.transfers().iter().any(|x| matches!(x.state, crate::engine::Going2::Now | crate::engine::Going2::Waiting));
            rt.block_on(s.engine.stop(if busy { Duration::ZERO } else { Duration::from_secs(5) }));
            if let Some(tg) = &s.tg {
                self.home.keep_login(&s.secrets.recovery(), &tg.login());
            }
        }
        if let Some(t) = self.tray.take() {
            t.close();
        }
    }

    fn quit(&mut self, ctx: &Context) {
        self.next = Some(Next::Quit);
        crate::single::closing();
        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
    }

    fn say(&mut self, text: impl Into<String>) {
        self.toast = Some(Toast { text: text.into(), until: Instant::now() + Duration::from_secs(5), undo: vec![], copied: None });
    }

    // ---- the shelf ----

    /// Opens the shelf that was set up, or the setup.
    fn open_shelf(&mut self) {
        if self.set.channel == 0 {
            self.screen = Screen::Setup(Box::new(setup::Setup::new(&self.set)));
            return;
        }
        self.screen = Screen::Opening;
        let (home, post) = (self.home.clone(), self.post.clone());
        let set = self.set.clone();
        let (in_sight, told) = (self.in_sight, self.told.clone());
        self.rt.spawn(async move {
            // The window of the password store has to come after this one, or
            // it's behind it.
            let asks = async {
                post.send(Msg::Asks);
                if in_sight {
                    let _ = tokio::time::timeout(Duration::from_secs(5), told.notified()).await;
                }
            };
            post.send(match home.secrets(asks).await {
                Ok(Some(Kept::Open(s))) => Msg::Opened(opened(&home, &set, s)),
                Ok(Some(Kept::Locked(s))) => Msg::Sealed(Box::new(s)),
                Ok(None) => Msg::Opened(Ok(None)),
                Err(e) => Msg::Opened(Err(e)),
            });
        });
    }

    fn open_with(&mut self, s: Secrets) {
        self.screen = Screen::Opening;
        let (home, set, post) = (self.home.clone(), self.set.clone(), self.post.clone());
        self.rt.spawn(async move { post.send(Msg::Opened(opened(&home, &set, s))) });
    }

    // ---- the passcode ----

    /// The name of the account, if there is one.
    fn account(&self) -> Option<&str> {
        self.shelf.as_ref()?.secrets.account.as_ref().map(|a| a.name.as_str())
    }
    fn has_passcode(&self) -> bool {
        self.shelf.as_ref().is_some_and(|s| s.secrets.lock.is_some())
    }

    /// Asks for the passcode from now on. The work goes on behind it.
    fn lock_now(&mut self) {
        let Some(s) = self.shelf.as_mut().filter(|s| s.secrets.lock.is_some() && self.lock.is_none()) else { return };
        s.coming.clear();
        self.lock = Some(lock::Locked::running(&s.secrets));
        if let Some(m) = &s.mount {
            m.shut(true);
        }
        // Nothing that was open stays in sight, or comes back by itself.
        self.toast = None;
        if let Screen::Main(f) = &mut self.screen {
            f.cover();
        }
        if let Some(c) = self.window.lock().as_ref() {
            egui::Popup::close_all(c);
            c.memory_mut(|m| m.stop_text_input());
            c.request_repaint();
        }
    }

    fn lock_if_unused(&mut self) {
        if !self.has_passcode() || self.lock.is_some() || self.set.lock_after == 0 {
            return;
        }
        let after = Duration::from_secs(self.set.lock_after as u64 * 60);
        #[cfg(debug_assertions)]
        let after = std::env::var("TELESHELF_LOCK_SECONDS").ok().and_then(|s| s.parse().ok()).map_or(after, Duration::from_secs);
        // Working in the folder is using it, too.
        let folder = self.shelf.as_ref().and_then(|s| s.mount.as_ref()).map_or(SystemTime::UNIX_EPOCH, |m| m.used());
        if self.used.max(folder).elapsed().is_ok_and(|d| d >= after) {
            self.lock_now();
        }
    }

    /// The right words were said.
    fn unlock(&mut self, s: Secrets) {
        self.lock = None;
        self.used = SystemTime::now();
        if s.lock.is_none() {
            let (home, post, s) = (self.home.clone(), self.post.clone(), s.clone());
            self.rt.spawn(async move {
                post.send(Msg::Say(match home.keep_secrets(&s).await {
                    Ok(_) => "The passcode is off. You can set a new one in the settings.".into(),
                    Err(e) => format!("You're in, but the passcode couldn't be taken off: {e}"),
                }));
            });
        }
        if let Some(x) = &mut self.shelf {
            x.secrets.lock = s.lock;
            if let Some(m) = &x.mount {
                m.shut(false);
            }
            let l = std::mem::take(&mut self.waiting);
            self.take_in(l);
            return;
        }
        self.open_with(s);
    }

    /// The shelf is there: show it and begin.
    fn enter(&mut self, o: Opened) {
        let w = self.window.clone();
        let last = Mutex::new(Instant::now() - Duration::from_secs(1));
        o.engine.set_hook(move || {
            // Many small steps are one picture.
            let mut l = last.lock();
            let wait = Duration::from_millis(80).saturating_sub(l.elapsed());
            if wait.is_zero() {
                *l = Instant::now();
            }
            if let Some(c) = w.lock().as_ref() {
                c.request_repaint_after(wait);
            }
        });
        o.engine.pause(self.set.paused);
        o.engine.start();
        if let Some(tg) = o.tg.clone() {
            // Kept once we're in, so that the next start needn't sign in.
            let (home, key, mut s) = (self.home.clone(), o.secrets.recovery(), o.engine.remote.status());
            let e = o.engine.clone();
            self.rt.spawn(async move {
                while !e.is_ready() {
                    let _ = tokio::time::timeout(Duration::from_secs(2), s.changed()).await;
                }
                home.keep_login(&key, &tg.login());
            });
        }
        let spare = o.engine.spare_channel();
        self.shared = Some(self.set.shared(spare));
        self.shelf = Some(Shelf { engine: o.engine, tg: o.tg, secrets: o.secrets, mount: None, to_open: vec![], coming: vec![], mount_problem: None });
        self.screen = Screen::Main(Default::default());
        self.mount();
        let l = std::mem::take(&mut self.waiting);
        self.take_in(l);
        let l = std::mem::take(&mut self.to_back_up);
        self.back_up(l);
        self.home.set_menu(self.set.menu);
        self.restyle();
        self.ask_account();
    }

    fn mount(&mut self) {
        let Some(s) = &mut self.shelf else { return };
        let old = s.mount.take();
        s.mount_problem = None;
        // Without a folder in sight, one is made out of sight once a file is
        // to be opened with another program.
        let shown = self.set.folder_on;
        let on = shown || !s.to_open.is_empty();
        let (e, at, post) = (s.engine.clone(), if shown { self.set.folder.clone() } else { self.home.hidden_folder() }, self.post.clone());
        self.rt.spawn_blocking(move || {
            // One after the other, should someone play with the switch.
            static TURN: parking_lot::Mutex<()> = parking_lot::Mutex::new(());
            let _turn = TURN.lock();
            // Waits for programs that are reading.
            unmount(old, on.then_some(&at));
            if on {
                post.send(Msg::Mounted(Mount::new(e, &at).map_err(|e| e.to_string())));
            }
        });
    }

    /// Whether the shelf is a folder the person can see.
    fn shows_folder(&self) -> bool {
        self.set.folder_on && self.shelf.as_ref().is_some_and(|s| s.mount.is_some())
    }

    /// Opens a file with its program once there's a folder to open it from.
    fn open_later(&mut self, id: Id) {
        let Some(s) = &mut self.shelf else { return };
        // There can't be one, so another program gets a copy to look at.
        if !crate::mount::there() {
            let (e, post, to) = (s.engine.clone(), self.post.clone(), self.home.hidden_folder());
            self.rt.spawn(async move {
                post.send(Msg::Say(match e.hand_out(id, to).await {
                    Ok(p) => {
                        open_outside(p);
                        "Opened as a copy. Changes to it don't come back to the shelf: that needs WinFsp.".into()
                    }
                    Err(why) => format!("It can't be opened with another program: {why}"),
                }));
            });
            return;
        }
        if self.set.folder_on
            && let Some(p) = &s.mount_problem
        {
            let p = p.clone();
            return self.say(format!("The folder isn't there, so other programs can't open it: {p}"));
        }
        let first = s.to_open.is_empty();
        if !s.to_open.contains(&id) {
            s.to_open.push(id);
        }
        if first && !self.set.folder_on {
            self.mount();
        }
    }

    /// Files from outside, into the folder that's shown.
    fn take_in(&mut self, l: Vec<PathBuf>) {
        if l.is_empty() {
            return;
        }
        match (&self.shelf, &self.screen) {
            // Which folder is shown is nobody's business now.
            _ if self.lock.is_some() => self.waiting.extend(l),
            (Some(s), Screen::Main(f)) => {
                // Dragged out of our own folder and back: that's a move.
                let to = f.folder();
                let at = s.mount.as_ref().map(|m| m.at());
                let (own, new): (Vec<PathBuf>, Vec<PathBuf>) = l.into_iter().partition(|p| at.is_some_and(|a| p.starts_with(a)));
                let ids: Vec<Id> = own.iter().filter_map(|p| s.engine.look(|ix| s.mount.as_ref()?.find(ix, p))).collect();
                s.engine.move_to(&ids, to);
                if !new.is_empty() {
                    s.engine.add_paths(to, new);
                }
            }
            _ => self.waiting.extend(l),
        }
    }

    /// Keeps folders on the shelf from now on.
    pub fn back_up(&mut self, l: Vec<PathBuf>) {
        let Some(s) = &self.shelf else { return self.to_back_up.extend(l) };
        let (e, post) = (s.engine.clone(), self.post.clone());
        self.rt.spawn_blocking(move || {
            for p in l {
                if let Err(why) = e.add_backup(&p, None) {
                    post.send(Msg::Say(why));
                }
            }
        });
    }

    fn got(&mut self, m: Msg) {
        match m {
            Msg::Wish(Wish::Show) => {
                if let Some(c) = self.window.lock().as_ref() {
                    c.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
                    c.send_viewport_cmd(egui::ViewportCommand::Focus);
                }
            }
            Msg::Wish(Wish::Quit) => {
                let c = self.window.lock().clone();
                if let Some(c) = c {
                    self.quit(&c);
                }
            }
            Msg::Wish(Wish::Add(l)) => self.take_in(l),
            Msg::Wish(Wish::Backup(l)) => self.back_up(l),
            Msg::Backup(p) => self.back_up(vec![p]),
            Msg::SyncFrom(id, path) => {
                if let (Screen::Main(f), None, Some(s)) = (&mut self.screen, &self.lock, &self.shelf)
                    && let Some(name) = s.engine.look(|ix| ix.get(id).map(|i| i.name.clone()))
                {
                    f.dialog = Some(dialogs::Dialog::Sync { id, name, path });
                }
            }
            Msg::Opened(Ok(Some(o))) => self.enter(o),
            // Set up once, but the secrets are gone: like on a new computer.
            Msg::Opened(Ok(None)) => {
                let mut s = setup::Setup::new(&self.set);
                s.begin_again();
                self.screen = Screen::Setup(Box::new(s));
            }
            Msg::Opened(Err(e)) => self.screen = Screen::Stuck(e.downcast_ref().map_or_else(|| Stuck::Other(format!("{e:#}")), |s| Stuck::Shut(*s))),
            Msg::Asks => {
                if matches!(self.screen, Screen::Opening) {
                    self.screen = Screen::Asking(0);
                }
            }
            Msg::Mounted(r) => {
                let Some(s) = &mut self.shelf else { return };
                match r {
                    Ok((m, aside)) => {
                        m.shut(self.lock.is_some());
                        for id in std::mem::take(&mut s.to_open) {
                            open_outside(s.engine.look(|ix| m.path_of(ix, id)));
                        }
                        s.mount = Some(m);
                        if let Some(a) = aside {
                            self.say(format!("There were files in the folder already. They're now in {}.", a.display()));
                        }
                    }
                    Err(e) => {
                        let wanted = !std::mem::take(&mut s.to_open).is_empty();
                        s.mount_problem = Some(e.clone());
                        if wanted {
                            self.say(format!("It can't be opened with another program: {e}"));
                        }
                    }
                }
            }
            Msg::Picked(to, l) => {
                if let Some(s) = &self.shelf {
                    s.engine.add_paths(to, l);
                }
            }
            Msg::SaveTo(to, ids) => {
                if let Some(s) = &self.shelf {
                    s.engine.save_copies(&ids, &to);
                    self.say(format!("Saving to {}", nice(&to)));
                }
            }
            Msg::Folder(p) => match &mut self.screen {
                Screen::Setup(s) => s.folder(p),
                _ => {
                    self.set.folder = p;
                    self.save();
                    self.mount();
                }
            },
            Msg::Setup(n) => {
                if let Screen::Setup(s) = &mut self.screen
                    && let Some(o) = s.news(n, &mut self.set)
                {
                    self.save();
                    self.home.set_autostart(self.set.autostart);
                    if self.tray.is_none() && self.set.tray {
                        self.tray = tray::Tray::start(self.post.clone(), &self.rt);
                    }
                    self.enter(o);
                    if self.home.had_no_store() {
                        self.say(format!("No password store was found, so your codes are in a file only you can read: {}", nice(&self.home.config.join("secrets.json"))));
                    }
                }
            }
            Msg::Viewed(id, img) => {
                let c = self.window.lock().clone();
                if let (Screen::Main(f), Some(c)) = (&mut self.screen, c) {
                    f.viewed(&c, id, img);
                }
            }
            Msg::Here(id, r) => self.is_here(id, r),
            Msg::Checked(r) => {
                if let Screen::Main(f) = &mut self.screen {
                    f.prefs.checked(r);
                }
            }
            Msg::Parts(s) => match &mut self.screen {
                Screen::Main(f) => f.prefs.parts_done(s),
                Screen::Setup(x) => x.parts_done(s),
                _ => {}
            }
            Msg::Sealed(s) => {
                self.screen = Screen::Opening;
                self.lock = Some(lock::Locked::at_start(*s));
            }
            Msg::Unlocked(Ok(s)) if self.lock.is_some() => self.unlock(*s),
            Msg::Unlocked(Err(e)) => {
                if let Some(l) = &mut self.lock {
                    l.failed(e);
                }
            }
            Msg::Unlocked(Ok(_)) => {}
            Msg::Lock => self.lock_now(),
            Msg::Passcode(r) => {
                match (r, &mut self.screen) {
                    (Ok(l), screen) => {
                        if let Some(s) = &mut self.shelf {
                            let had = s.secrets.lock.is_some();
                            let said = match (had, l.is_some()) {
                                (_, false) => "The passcode is off.",
                                (true, _) => "The passcode is changed.",
                                _ => "The passcode is set. Ctrl+L locks Teleshelf at once.",
                            };
                            s.secrets.lock = l;
                            if let Screen::Main(f) = screen {
                                f.dialog = None;
                            }
                            self.used = SystemTime::now();
                            self.say(said);
                        }
                    }
                    (Err(e), Screen::Main(f)) => {
                        if let Some(dialogs::Dialog::Passcode(p)) = &mut f.dialog {
                            p.busy = false;
                            p.problem = Some(e);
                        }
                    }
                    _ => {}
                }
            }
            Msg::Left => {
                self.set = self.home.settings();
                self.open_shelf();
            }
            Msg::Account(r) => {
                let Screen::Main(f) = &mut self.screen else { return };
                match r {
                    Ok((a, s)) => {
                        f.dialog = None;
                        if let Some(x) = &mut self.shelf {
                            x.secrets.account = a;
                            self.share_at = Some(Instant::now() + Duration::from_secs(2));
                            let (home, secrets, post) = (self.home.clone(), x.secrets.clone(), self.post.clone());
                            self.rt.spawn(async move {
                                if let Err(e) = home.keep_secrets(&secrets).await {
                                    post.send(Msg::Say(format!("The login couldn't be kept on this computer: {e}")));
                                }
                            });
                        }
                        self.say(s);
                    }
                    Err(e) => {
                        if let Some(dialogs::Dialog::Account(a)) = &mut f.dialog {
                            a.busy = false;
                            a.problem = Some(e);
                        } else {
                            self.say(e);
                        }
                    }
                }
            }
            Msg::Say(s) => self.say(s),
            Msg::Newest(r) => self.newest(r),
            Msg::Renewed(r) => self.renewed(r),
            Msg::Shared(s) => self.take_shared(s),
            Msg::Moved(set, s) => {
                self.set = set;
                self.open_with(*s);
            }
            Msg::Behind(Some(b)) => {
                if let Some(s) = &self.shelf {
                    if s.engine.set_background(Some(&b)).is_some() {
                        self.set.back = crate::home::Back::Picture;
                        self.save();
                    } else {
                        self.say("The picture couldn't be kept: is the disk full?");
                    }
                }
            }
            Msg::Face(Ok(i)) => {
                if let Screen::Main(f) = &mut self.screen
                    && self.lock.is_none()
                {
                    f.dialog = Some(dialogs::Dialog::Face(face::Crop::new(i)));
                }
            }
            Msg::Face(Err(why)) => self.say(why),
            Msg::Behind(None) => self.say("That picture can't be read."),
            Msg::Spare(r) => {
                if let Screen::Main(f) = &mut self.screen {
                    f.prefs.spare_found(r);
                }
            }
            Msg::Safe(r) => {
                if let Screen::Main(f) = &mut self.screen {
                    f.prefs.safe_done(r);
                }
            }
        }
    }

    /// Goes on with the spare channel, as the main one is lost.
    fn move_to_spare(&mut self) {
        self.music = None;
        let Some(mut s) = self.shelf.take() else { return };
        self.screen = Screen::Opening;
        self.share_at = None;
        let (home, post, mut set) = (self.home.clone(), self.post.clone(), self.set.clone());
        self.rt.spawn(async move {
            let m = s.mount.take();
            let _ = tokio::task::spawn_blocking(move || unmount(m, None)).await;
            if let Some((channel, title, lost)) = s.engine.move_to_spare().await {
                (set.channel, set.channel_title) = (channel, title);
                set.changed = crate::model::now();
                let _ = home.save(&set);
                post.send(Msg::Say(match lost {
                    0 => format!("{} is your shelf now.", set.channel_title),
                    n => format!("{} is your shelf now. {} not been copied in time.", set.channel_title, show::count(n, "file had", "files had")),
                }));
            }
            // Whoever has the old engine lets go of it first.
            let (secrets, e) = (s.secrets.clone(), Arc::downgrade(&s.engine));
            drop(s);
            for _ in 0..100 {
                if e.strong_count() == 0 {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            post.send(Msg::Moved(set, Box::new(secrets)));
        });
    }

    /// Takes the shelf off this computer.
    fn leave(&mut self) {
        self.music = None;
        let Some(mut s) = self.shelf.take() else { return };
        self.screen = Screen::Opening;
        let (home, post) = (self.home.clone(), self.post.clone());
        self.rt.spawn(async move {
            // Unmounting waits for programs that are reading.
            let m = s.mount.take();
            let _ = tokio::task::spawn_blocking(move || unmount(m, None)).await;
            s.engine.stop(Duration::from_secs(20)).await;
            drop(s);
            if let Err(e) = home.leave().await {
                post.send(Msg::Say(e.to_string()));
            }
            post.send(Msg::Left);
        });
    }

    fn set_tray(&mut self) {
        if !self.set.tray {
            if let Some(t) = self.tray.take() {
                t.close();
            }
        } else if self.tray.is_none() {
            self.tray = tray::Tray::start(self.post.clone(), &self.rt);
            if self.tray.is_none() {
                self.set.tray = false;
                self.say("There's no panel here that shows icons.");
            }
        }
    }

    fn update_tray(&mut self) {
        if let Some(t) = &self.tray {
            t.update(self.shelf.as_ref().map(|s| &s.engine), self.lock.is_some(), self.has_passcode());
        }
    }

    // ---- drawing ----

    fn draw(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        while let Ok(m) = self.rx.try_recv() {
            self.got(m);
        }
        #[cfg(target_os = "linux")]
        {
            let l = self.dnd.as_mut().map(|d| d.dropped()).unwrap_or_default();
            self.take_in(l);
        }
        let l: Vec<PathBuf> = ctx.input(|i| i.raw.dropped_files.iter().map(|f| f.path().to_path_buf()).collect());
        self.take_in(l);
        #[cfg(debug_assertions)]
        {
            let l = std::mem::take(&mut self.script.drops);
            self.take_in(l);
        }
        // Watching is using it.
        if matches!(&self.screen, Screen::Main(f) if f.playing()) {
            self.used = SystemTime::now();
        }
        // First, so that whoever comes back to it sees nothing.
        self.lock_if_unused();
        if ctx.input(|i| i.events.iter().any(|e| matches!(e, egui::Event::PointerMoved(_) | egui::Event::PointerButton { .. } | egui::Event::Key { .. } | egui::Event::Text(_) | egui::Event::MouseWheel { .. }))) {
            self.used = SystemTime::now();
        }
        if ctx.input_mut(|i| i.consume_key(egui::Modifiers::CTRL, egui::Key::L)) {
            self.lock_now();
        }
        let size = ctx.content_rect().size();
        if !ctx.input(|i| i.viewport().maximized == Some(true) || i.viewport().fullscreen == Some(true)) {
            self.set.size = (size.x, size.y);
        }
        if ctx.input_mut(|i| i.consume_key(egui::Modifiers::CTRL, egui::Key::Q)) {
            self.quit(&ctx);
        }
        self.update_tray();
        self.share();
        self.renew();
        if let Some(g) = &mut self.gfx {
            g.rest(&ctx);
        }
        if let Some(n) = self.shelf.as_ref().and_then(|s| s.engine.note()) {
            self.say(n.text);
            if let (Some(c), Some(x)) = (n.copied, &mut self.toast) {
                x.copied = Some(c);
                x.until = Instant::now() + Duration::from_secs(14);
            }
        }

        let all = ui.max_rect();
        ui.painter().rect_filled(all, 0.0, self.t.bg);
        let edge = frame::edges(&ctx, &self.t);
        let (top, full) = all.split_top_bottom_at_y(all.top() + frame::BAR);
        // Like the number of unread messages: what isn't in the channel yet.
        let left = if let (Screen::Main(f), None) = (&self.screen, &self.lock) { f.left() } else { 0 };
        if frame::bar(ui, &self.t, top, &if left > 0 { format!("Teleshelf ({left})") } else { "Teleshelf".into() }, self.has_passcode() && self.lock.is_none()) {
            self.lock_now();
        }
        let mut lock = self.lock.take();
        if let Some(l) = &mut lock {
            l.draw(self, ui, full);
            self.lock = lock;
        } else {
            self.draw_screen(ui, full);
        }
        // Above the bar with the music.
        let full = if self.music.is_some() && self.lock.is_none() { full.with_max_y(full.bottom() - music::TALL) } else { full };
        let up = if self.lock.is_none() { self.draw_coming(ui, full) } else { 0.0 };
        self.draw_toast(ui, full.with_max_y(full.bottom() - up));
        frame::pointer(&ctx, edge);
        #[cfg(debug_assertions)]
        {
            self.script.cursor = ctx.output(|o| o.cursor_icon);
            self.script.place = match &self.screen {
                _ if self.lock.is_some() => "Locked".into(),
                Screen::Setup(s) => s.place(),
                Screen::Main(f) => format!("Main {} {}", if self.shelf.as_ref().is_some_and(|s| s.engine.is_ready()) { "ready" } else { "" }, f.says()),
                Screen::Opening => "Opening".into(),
                Screen::Asking(_) => "Asking".into(),
                Screen::Stuck(Stuck::Shut(s)) => format!("Stuck {s}"),
                Screen::Stuck(Stuck::Other(w)) => format!("Stuck {w}"),
            };
        }
        // The things that change by themselves: speeds, times.
        ctx.request_repaint_after(Duration::from_secs(if self.shelf.is_some() { 2 } else { 10 }));
    }

    fn draw_screen(&mut self, ui: &mut egui::Ui, full: egui::Rect) {
        let mut screen = std::mem::replace(&mut self.screen, Screen::Opening);
        match &mut screen {
            Screen::Opening => {
                theme::text(ui.painter(), full.center(), egui::Align2::CENTER_CENTER, "Opening your shelf…", 14.0, theme::W::N, self.t.sub, 400.0);
            }
            Screen::Asking(drawn) => {
                *drawn = drawn.saturating_add(1);
                match *drawn {
                    // It's on the screen a little after it was drawn.
                    0..20 => ui.ctx().request_repaint(),
                    20 => self.told.notify_one(),
                    _ => {}
                }
                let text = "Your shelf's keys are in this computer's password store, and it's locked. Type its password in the small window that opens. On KDE that's the password of KDE Wallet.\n\nIs that window hidden behind this one?";
                // Above the middle, where that window comes up.
                let top = full.with_max_y((full.top() + 270.0).min(full.bottom()));
                if self.notice(ui, top, "Type your password to open your shelf", text, Some("Bring it to the front")) {
                    // This one comes back when that's settled.
                    self.aside = true;
                    self.next = Some(Next::Hide);
                    ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
                }
            }
            Screen::Stuck(why) => {
                let (title, text, button) = match why {
                    Stuck::Shut(Shut::Locked) => ("Your password store is locked", "Teleshelf needs the keys in it to open your shelf. Press Unlock, then type the store's password in the window that opens. On KDE that's the password of KDE Wallet.".into(), "Unlock"),
                    Stuck::Shut(Shut::Missing) => ("Your password store isn't running", "Your shelf's keys are in this computer's password store, for example KDE Wallet, GNOME Keyring or KeePassXC. Start it, then try again.".into(), "Try again"),
                    Stuck::Other(why) => ("Teleshelf can't open your shelf", format!("Either the keys in this computer's password store or the files in Teleshelf's folder can't be read. Try again, or start the computer again if that doesn't help.\n\n{why}"), "Try again"),
                };
                if self.notice(ui, full, title, &text, Some(button)) {
                    // What's shown next is up to that.
                    return self.open_shelf();
                }
            }
            Screen::Setup(s) => {
                s.draw(ui, full, &self.t, &self.rt, &self.post, &self.home);
                if s.light == self.t.dark {
                    self.set.light = s.light;
                    self.restyle();
                }
            }
            Screen::Main(f) => f.draw(self, ui, full),
        }
        // Unless something in there went on to the next one.
        if matches!(self.screen, Screen::Opening) {
            self.screen = screen;
        }
    }

    /// Something the person has to know or do before there's a shelf to show.
    /// True if the button was pressed.
    fn notice(&self, ui: &mut egui::Ui, full: egui::Rect, title: &str, text: &str, button: Option<&str>) -> bool {
        use egui::{Align2, Rect, vec2};
        let c = full.center();
        let w = (full.width() - 60.0).min(460.0);
        theme::icon(ui.painter(), theme::Ic::Key, c - vec2(0.0, 110.0), 44.0, self.t.sub);
        theme::text(ui.painter(), c - vec2(0.0, 62.0), Align2::CENTER_CENTER, title, 19.0, theme::W::B, self.t.ink, w + 40.0);
        let r = theme::para(ui.painter(), c - vec2(w / 2.0, 36.0), text, 13.0, theme::W::N, self.t.sub, w);
        button.is_some_and(|b| widgets::button_at(ui, &self.t, Rect::from_center_size(egui::pos2(c.x, r.bottom() + 36.0), vec2(150.0, 36.0)), b, widgets::Kind::Main, true).clicked())
    }

    fn draw_toast(&mut self, ui: &mut egui::Ui, full: egui::Rect) {
        use egui::{Align2, Id as EId, Order, Rect, pos2, vec2};
        let Some(x) = &self.toast else { return };
        if Instant::now() > x.until {
            self.toast = None;
            return;
        }
        ui.ctx().request_repaint_after(x.until - Instant::now());
        let (words, undo, copied) = (x.text.clone(), x.undo.clone(), x.copied.clone());
        let label = if copied.is_some() { "Keep synced…" } else { "Undo" };
        let t = self.t;
        let mut done = false;
        egui::Area::new(EId::unique("toast")).order(Order::Tooltip).fixed_pos(pos2(0.0, 0.0)).show(ui.ctx(), |ui| {
            let g = theme::line(ui.painter(), &words, 13.0, theme::W::N, t.ink, (full.width() - 180.0).min(620.0));
            let more = !undo.is_empty() || copied.is_some();
            let extra = if more { widgets::wide(ui, label) + 4.0 } else { 0.0 };
            let r = Rect::from_center_size(pos2(full.center().x, full.bottom() - 84.0), vec2(g.size().x + 32.0 + extra, 38.0));
            ui.painter().add(egui::Shadow { offset: [0, 3], blur: 16, spread: 0, color: egui::Color32::from_black_alpha(90) }.as_shape(r, 11));
            ui.painter().rect(r, 11.0, t.menu, egui::Stroke::new(1.0, t.line), egui::StrokeKind::Inside);
            theme::text(ui.painter(), pos2(r.left() + 16.0, r.center().y), Align2::LEFT_CENTER, &words, 13.0, theme::W::N, t.ink, g.size().x + 1.0);
            if more && widgets::button_at(ui, &t, Rect::from_min_max(pos2(r.right() - extra - 2.0, r.top() + 5.0), pos2(r.right() - 6.0, r.bottom() - 5.0)), label, widgets::Kind::Link, true).clicked() {
                done = true;
            }
        });
        if done {
            if let Some((id, path)) = copied {
                self.got(Msg::SyncFrom(id, Some(path)));
            } else if let Some(s) = &self.shelf {
                s.engine.restore_items(&undo);
            }
            self.toast = None;
        }
    }
}

/// Only where tasks can be started.
fn opened(home: &Home, set: &Settings, secrets: Secrets) -> anyhow::Result<Option<Opened>> {
    let (engine, tg) = home.open(set, &secrets)?;
    Ok(Some(Opened { engine, tg, secrets }))
}

/// The app's own picture.
fn logo(ui: &egui::Ui, r: egui::Rect) {
    let id = egui::Id::unique("logo");
    let tex = ui.data(|d| d.get_temp::<egui::TextureHandle>(id)).unwrap_or_else(|| {
        let i = pictures::unpack(include_bytes!("../../assets/teleshelf-256.png"), 256).expect("a good picture");
        let o = egui::TextureOptions { mipmap_mode: Some(egui::TextureFilter::Linear), ..egui::TextureOptions::LINEAR };
        let t = ui.ctx().load_texture("logo", i, o);
        ui.data_mut(|d| d.insert_temp(id, t.clone()));
        t
    });
    ui.painter().image(tex.id(), r, egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)), egui::Color32::WHITE);
}

/// A path the way people write it.
pub fn nice(p: &std::path::Path) -> String {
    match p.strip_prefix(crate::os::home()).ok().map(|r| r.to_path_buf()) {
        Some(r) if r.as_os_str().is_empty() => "~".into(),
        // Nobody writes it with a tilde on Windows.
        Some(r) if !cfg!(windows) => format!("~/{}", r.display()),
        _ => p.display().to_string(),
    }
}

pub use crate::os::open_outside;

/// And takes the bare folder away, unless it's used again.
fn unmount(m: Option<Mount>, keep: Option<&PathBuf>) {
    if let Some(m) = m {
        let at = m.at().to_path_buf();
        drop(m);
        if keep != Some(&at) {
            Mount::forget(&at);
        }
    }
}
