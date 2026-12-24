//! The settings: a list of rows, each with a page of its own behind it.

use super::backdrop::{Backdrop, prepare};
use super::dialogs::{Dialog, Sure};
use super::files::Act;
use super::pictures::Pictures;
use super::files::bar;
use super::theme::*;
use super::widgets::*;
use super::{App, Msg, nice, show};
use crate::engine::{Checked, Engine, Pace, SpareState, Step};
use crate::home::{Back, Theme};
use crate::model::Id;
use crate::tg::Channel;
use eframe::egui::{self, Align2, Color32, Id as EId, Rect, Sense, Stroke, StrokeKind, Ui, pos2, vec2};
use parking_lot::Mutex;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::task::AbortHandle;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum At {
    #[default]
    Main,
    Account,
    Passcode,
    Looks,
    Storage,
    Safe,
    Twins,
    Speed,
    Folder,
    Backups,
    Spare,
    Repair,
}

impl At {
    fn name(self) -> &'static str {
        match self {
            At::Main => "Settings",
            At::Account => "Account",
            At::Passcode => "Passcode",
            At::Looks => "Appearance",
            At::Storage => "Storage",
            At::Safe => "Free up space on this PC",
            At::Twins => "Duplicates",
            At::Speed => "Speed",
            At::Folder => "Folder on this PC",
            At::Backups => "Synced folders",
            At::Spare => "Spare channel",
            At::Repair => "Check and repair",
        }
    }
    fn up(self) -> At {
        if matches!(self, At::Safe | At::Twins) { At::Storage } else { At::Main }
    }
}

/// Looking for the spare channel.
#[derive(Default)]
enum Seek {
    #[default]
    No,
    Listening(AbortHandle),
    Found(Channel),
    Failed(String),
}

/// Checking what's safe to delete here.
#[derive(Default)]
enum Safe {
    #[default]
    No,
    /// Which folder, once it's chosen, and how far it is.
    Going(AbortHandle, Arc<Mutex<(Option<PathBuf>, Step)>>),
    Done(Checked),
    Failed(String),
}

#[derive(Default)]
pub struct Prefs {
    pub at: At,
    checking: bool,
    result: Option<String>,
    unlocking: bool,
    parts: Option<String>,
    /// How much is here and on the shelf: used, files, bytes.
    sums: Option<(Instant, u64, usize, u64)>,
    spare: Option<(Instant, Option<SpareState>)>,
    twins: Option<(u64, Vec<Vec<Id>>)>,
    seek: Seek,
    safe: Safe,
    up: Option<String>,
    down: Option<String>,
    cache: Option<String>,
}

/// What a page may use besides the app.
pub struct Around<'a> {
    pub face: &'a mut super::face::Face,
    pub dialog: &'a mut Option<Dialog>,
    pub pics: &'a mut Pictures,
    pub back: &'a mut Backdrop,
    pub acts: &'a mut Vec<Act>,
}

const WIDTH: f32 = 560.0;
const ROW: f32 = 42.0;
/// Where words begin after an icon.
const WORDS: f32 = 54.0;

/// Draws from the top down.
struct Pane<'a> {
    ui: &'a mut Ui,
    t: Th,
    x: f32,
    w: f32,
    y: f32,
}

impl Pane<'_> {
    fn title(&mut self, s: &str) {
        text(self.ui.painter(), pos2(self.x + 16.0, self.y + 9.0), Align2::LEFT_CENTER, s, 13.0, W::M, self.t.link, self.w - 32.0);
        self.y += 23.0;
    }
    /// Says in grey what the card above is about.
    fn note(&mut self, s: &str) {
        let g = para(self.ui.painter(), pos2(self.x + 16.0, self.y - 4.0), s, 12.5, W::N, self.t.sub, self.w - 32.0);
        self.y += g.height() + 10.0;
    }
    /// Like a note, but in the card.
    fn say(&mut self, s: &str, c: Color32) {
        let g = para(self.ui.painter(), pos2(self.x + 16.0, self.y + 7.0), s, 13.0, W::N, c, self.w - 32.0);
        self.y += g.height() + 16.0;
    }
    /// The card goes behind what's drawn in it, once its height is known.
    fn card(&mut self, f: impl FnOnce(&mut Pane)) {
        let under = self.ui.painter().add(egui::Shape::Noop);
        let top = self.y;
        self.y += 4.0;
        f(self);
        self.y += 4.0;
        let b = Rect::from_min_max(pos2(self.x, top), pos2(self.x + self.w, self.y));
        let t = &self.t;
        self.ui.painter().set(under, egui::epaint::RectShape::new(b, 11.0, if t.dark { t.side } else { t.bg }, Stroke::new(1.0, if t.dark { t.side } else { t.line }), StrokeKind::Inside));
        self.y += 12.0;
    }
    /// A whole line to click on.
    fn bar(&mut self, name: &str, tall: f32) -> (Rect, egui::Response) {
        let b = Rect::from_min_size(pos2(self.x, self.y), vec2(self.w, tall));
        self.y += tall;
        let q = self.ui.interact(b, EId::unique(("setting", name)), Sense::click());
        let h = self.ui.ctx().animate_bool_with_time(q.id, q.hovered() || q.has_focus(), 0.08);
        self.ui.painter().rect_filled(b.shrink2(vec2(4.0, 0.0)), 8.0, self.t.ink.gamma_multiply(h * 0.05));
        if q.hovered() {
            self.ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        named(&q, name);
        (b, q)
    }
    fn sign(&self, b: Rect, i: Ic, c: Color32) {
        let r = Rect::from_center_size(pos2(b.left() + 29.0, b.center().y), vec2(26.0, 26.0));
        self.ui.painter().rect_filled(r, 7.0, c);
        icon(self.ui.painter(), i, r.center(), 17.0, Th::ON);
    }
    /// Leads to a page, and says how things are there.
    fn row(&mut self, i: Ic, c: usize, name: &str, value: &str) -> bool {
        let (b, q) = self.bar(name, ROW);
        self.sign(b, i, COLOURS[c]);
        let p = self.ui.painter();
        let v = text(p, pos2(b.right() - 16.0, b.center().y), Align2::RIGHT_CENTER, value, 13.0, W::N, self.t.link, self.w * 0.45);
        text(p, pos2(b.left() + WORDS, b.center().y), Align2::LEFT_CENTER, name, 13.5, W::M, self.t.ink, v.left() - b.left() - WORDS - 10.0);
        q.clicked()
    }
    /// Does something at once.
    fn act(&mut self, i: Ic, name: &str, bad: bool) -> bool {
        let (b, q) = self.bar(name, 38.0);
        let c = if bad { self.t.danger } else { self.t.link };
        icon(self.ui.painter(), i, pos2(b.left() + 29.0, b.center().y), 19.0, c);
        text(self.ui.painter(), pos2(b.left() + WORDS, b.center().y), Align2::LEFT_CENTER, name, 13.5, W::M, c, self.w - WORDS - 16.0);
        q.clicked()
    }
    /// The whole line turns it on and off.
    fn switch(&mut self, sign: Option<(Ic, usize)>, name: &str, on: &mut bool) -> bool {
        let (b, q) = self.bar(name, ROW);
        if let Some((i, c)) = sign {
            self.sign(b, i, COLOURS[c]);
        }
        let x = b.left() + if sign.is_some() { WORDS } else { 16.0 };
        text(self.ui.painter(), pos2(x, b.center().y), Align2::LEFT_CENTER, name, 13.5, W::M, self.t.ink, b.right() - x - 62.0);
        let turned = switch_at(self.ui, &self.t, pos2(b.right() - 16.0, b.center().y), name, on).changed();
        if q.clicked() && !turned {
            *on = !*on;
            return true;
        }
        turned
    }
    /// Words on the left, room for something on the right.
    fn line(&mut self, name: &str) -> Rect {
        let b = Rect::from_min_size(pos2(self.x, self.y), vec2(self.w, ROW));
        self.y += ROW;
        text(self.ui.painter(), pos2(b.left() + 16.0, b.center().y), Align2::LEFT_CENTER, name, 13.5, W::M, self.t.ink, self.w - 32.0);
        b
    }
    /// A line for each, one of them chosen.
    fn choose<T: PartialEq + Copy>(&mut self, all: &[(T, &str)], now: &mut T) -> bool {
        let mut hit = false;
        for (v, name) in all {
            let (b, q) = self.bar(name, 34.0);
            ring_button(self.ui.painter(), &self.t, pos2(b.left() + 29.0, b.center().y), v == now);
            text(self.ui.painter(), pos2(b.left() + WORDS, b.center().y), Align2::LEFT_CENTER, name, 13.5, W::N, self.t.ink, self.w - WORDS - 16.0);
            if q.clicked() && v != now {
                *now = *v;
                hit = true;
            }
        }
        hit
    }
    /// A number with its unit. Returns it once it's been put in.
    fn number(&mut self, r: Rect, name: &str, unit: &str, now: f64, edit: &mut Option<String>) -> Option<f64> {
        let t = self.t;
        let u = line(self.ui.painter(), unit, 13.0, W::N, t.sub, 60.0).size().x;
        let b = Rect::from_min_size(pos2(r.right() - 16.0 - u - 8.0 - 76.0, r.center().y - 15.0), vec2(76.0, 30.0));
        text(self.ui.painter(), pos2(r.right() - 16.0, r.center().y), Align2::RIGHT_CENTER, unit, 13.0, W::N, t.sub, 60.0);
        let id = EId::unique(("number", name));
        let mut s = edit.clone().unwrap_or_else(|| if now == 0.0 { String::new() } else { format!("{}", (now * 100.0).round() / 100.0) });
        let bad = !s.trim().is_empty() && s.trim().replace(',', ".").parse::<f64>().is_err();
        let q = field(self.ui, &t, b, id, &mut s, Field { hint: "No limit", bad, size: 13.0, ..Default::default() });
        if q.changed() {
            *edit = Some(s.clone());
        }
        if q.lost_focus()
            && let Some(s) = edit.take()
        {
            let s = s.trim().replace(',', ".");
            return if s.is_empty() { Some(0.0) } else { s.parse().ok().filter(|n: &f64| *n >= 0.0) };
        }
        None
    }
    /// A slider from 0 to 1. Returns whether it moved, and whether it was let go.
    fn slider(&mut self, name: &str, now: &mut f32) -> (bool, bool) {
        let r = self.line(name);
        let b = Rect::from_min_max(pos2(r.left() + r.width() * 0.42, r.top()), pos2(r.right() - 24.0, r.bottom()));
        slide(self.ui, &self.t, b, name, now)
    }
    fn progress(&mut self, share: f32) {
        bar(self.ui.painter(), Rect::from_min_size(pos2(self.x + 16.0, self.y + 4.0), vec2(self.w - 32.0, 4.0)), share, &self.t);
        self.y += 14.0;
    }
}

impl Prefs {
    pub fn checked(&mut self, r: Result<Vec<Id>, String>) {
        self.checking = false;
        self.result = Some(match r {
            Ok(l) if l.is_empty() => "Everything is there.".into(),
            Ok(l) => format!("{} missing something in the channel. {}", show::count(l.len(), "file is", "files are"), if l.len() == 1 { "It's in the trash now, or was deleted in Telegram." } else { "Perhaps messages were deleted in Telegram." }),
            Err(e) => e,
        });
    }
    pub fn parts_done(&mut self, s: String) {
        self.unlocking = false;
        self.parts = Some(s);
    }
    pub fn spare_found(&mut self, r: Result<Channel, String>) {
        // Stopped meanwhile: then it's no longer of interest.
        if matches!(self.seek, Seek::Listening(_)) {
            self.seek = match r {
                Ok(c) => Seek::Found(c),
                Err(e) => Seek::Failed(e),
            };
        }
    }
    pub fn safe_done(&mut self, r: Result<Checked, String>) {
        if matches!(self.safe, Safe::Going(..)) {
            self.safe = match r {
                Ok(c) => Safe::Done(c),
                // No folder was chosen.
                Err(e) if e.is_empty() => Safe::No,
                Err(e) => Safe::Failed(e),
            };
        }
    }
    /// Moves what was found to be safe to this computer's trash.
    pub fn trash_here(&mut self, app: &App, e: &Arc<Engine>) {
        let Safe::Done(c) = &mut self.safe else { return };
        let (l, e, post) = (std::mem::take(&mut c.safe), e.clone(), app.post.clone());
        self.safe = Safe::No;
        app.rt.spawn_blocking(move || {
            let (n, why) = e.trash_here(&l);
            let s = format!("{} now in this PC's trash.", show::count(n, "file is", "files are"));
            post.send(Msg::Say(match why {
                Some(w) => format!("{s} {w}"),
                None => format!("{s} Empty it to get the space back."),
            }));
        });
    }
    /// The spare is another one now, or none.
    pub fn spare_changed(&mut self) {
        self.spare = None;
        self.seek = Seek::No;
    }

    pub fn draw(&mut self, app: &mut App, e: &Arc<Engine>, ui: &mut Ui, r: Rect, a: &mut Around) {
        let t = app.t;
        ui.painter().rect_filled(r, 0.0, t.page());
        let head = Rect::from_min_size(r.min, vec2(r.width(), super::files::HEAD));
        ui.painter().rect_filled(head, 0.0, if t.dark { t.side } else { t.bg });
        ui.painter().hline(r.x_range(), head.bottom(), Stroke::new(1.0, if t.dark { t.rail } else { t.line }));
        let mut x = r.left() + 16.0;
        if self.at != At::Main {
            let b = Rect::from_min_size(pos2(r.left() + 8.0, head.center().y - 17.0), vec2(34.0, 34.0));
            let esc = a.dialog.is_none() && ui.is_enabled() && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape));
            if icon_button(ui, &t, b, Ic::Back, "Back", t.sub).clicked() || esc {
                self.at = self.at.up();
            }
            x += 34.0;
        }
        text(ui.painter(), pos2(x, head.center().y), Align2::LEFT_CENTER, self.at.name(), 15.0, W::M, t.ink, r.right() - x - 10.0);
        let body = Rect::from_min_max(head.left_bottom() + vec2(0.0, 1.0), r.max);
        let mut c = ui.new_child(egui::UiBuilder::new().max_rect(body));
        c.set_clip_rect(body.intersect(ui.clip_rect()));
        let was = app.set.clone();
        egui::ScrollArea::vertical().id_salt(("prefs", self.at as u8)).auto_shrink(false).show(&mut c, |ui| {
            let w = WIDTH.min(body.width() - 28.0);
            let top = ui.min_rect().min;
            let mut p = Pane { t, x: top.x + (body.width() - w) / 2.0, w, y: top.y + 14.0, ui };
            match self.at {
                At::Main => self.main(app, e, &mut p, a),
                At::Account => self.account(app, &mut p, a),
                At::Passcode => self.passcode(app, &mut p, a),
                At::Looks => self.looks(app, e, &mut p, a),
                At::Storage => self.storage(app, e, &mut p),
                At::Safe => self.free(app, e, &mut p, a),
                At::Twins => self.twins(app, e, &mut p, a),
                At::Speed => self.speed(app, &mut p),
                At::Folder => self.folder(app, &mut p),
                At::Backups => self.backups(app, e, &mut p),
                At::Spare => self.spare(app, e, &mut p, a),
                At::Repair => self.repair(app, e, &mut p),
            }
            let y = p.y;
            ui.allocate_rect(Rect::from_min_max(top, pos2(top.x + 10.0, y + 6.0)), Sense::hover());
        });
        // Whatever was changed is saved, except while a slider is on its way.
        app.unsaved |= app.set != was;
        if app.unsaved && !ui.input(|i| i.pointer.any_down()) {
            app.unsaved = false;
            e.set_limits(app.set.limits.clone());
            app.save();
        }
    }

    fn sums(&mut self, e: &Engine) -> (u64, usize, u64) {
        if self.sums.is_none_or(|s| s.0.elapsed().as_secs() > 5) {
            let (n, size) = e.look(|ix| ix.all().filter_map(|i| i.content.as_ref()).fold((0, 0), |a, c| (a.0 + 1, a.1 + c.size)));
            self.sums = Some((Instant::now(), e.cache_size(), n, size));
        }
        self.sums.map(|s| (s.1, s.2, s.3)).unwrap_or_default()
    }
    fn spare_now(&mut self, e: &Engine) -> Option<SpareState> {
        if self.spare.as_ref().is_none_or(|s| s.0.elapsed() > Duration::from_secs(1)) {
            self.spare = Some((Instant::now(), e.spare_state()));
        }
        self.spare.as_ref().and_then(|s| s.1.clone())
    }

    // ---- the pages ----

    fn main(&mut self, app: &mut App, e: &Arc<Engine>, p: &mut Pane, a: &mut Around) {
        let t = p.t;
        let (used, files, bytes) = self.sums(e);
        // Who and what this is about.
        let c = pos2(p.x + 46.0, p.y + 34.0);
        a.face.draw(app, e, p.ui, c, 60.0);
        let title = if app.set.channel_title.is_empty() { "Your shelf" } else { &app.set.channel_title };
        let x = p.x + 90.0;
        let w = p.w - 106.0;
        text(p.ui.painter(), pos2(x, p.y + 17.0), Align2::LEFT_CENTER, title, 16.5, W::B, t.ink, w);
        let st = e.remote.status().borrow().clone();
        let (state, good) = if st.trouble.is_some() { ("There's a problem", false) } else if st.offline { ("No connection", false) } else if e.is_ready() { ("Connected", true) } else { ("Connecting…", true) };
        let by = if app.set.bot.is_empty() { String::new() } else { format!(" through @{}", app.set.bot) };
        text(p.ui.painter(), pos2(x, p.y + 38.0), Align2::LEFT_CENTER, &format!("{state}{by}"), 13.0, W::N, if good { t.link } else { t.warn }, w);
        text(p.ui.painter(), pos2(x, p.y + 56.0), Align2::LEFT_CENTER, &format!("{}, {}", show::count(files, "file", "files"), show::size(bytes)), 13.0, W::N, t.sub, w);
        p.y += 82.0;

        let on = |b: bool| if b { "On" } else { "Off" };
        p.card(|p| {
            if crate::account::there() && p.row(Ic::Person, 5, "Account", app.account().unwrap_or("None yet")) {
                self.at = At::Account;
            }
            if !crate::account::there() && p.row(Ic::Key, 5, "Recovery key", "") {
                self.at = At::Account;
            }
            if p.row(Ic::Lock, 2, "Passcode", on(app.has_passcode())) {
                self.at = At::Passcode;
            }
        });
        p.card(|p| {
            if p.row(if t.dark { Ic::Moon } else { Ic::Sun }, 4, "Appearance", app.set.theme().name()) {
                self.at = At::Looks;
            }
            if p.row(Ic::Pack, 3, "Storage", &format!("{} on this PC", show::size(used))) {
                self.at = At::Storage;
            }
            let l = &app.set.limits;
            if p.row(Ic::Up, 6, "Speed", if l.up + l.down == 0 { "No limit" } else { "Limited" }) {
                self.at = At::Speed;
            }
            if p.row(Ic::Folder, 0, "Folder on this PC", on(app.set.folder_on)) {
                self.at = At::Folder;
            }
            let n = e.backups().len();
            if p.row(Ic::Sync, 2, "Synced folders", &if n == 0 { "None".into() } else { show::count(n, "folder", "folders") }) {
                self.at = At::Backups;
            }
        });
        p.card(|p| {
            let s = self.spare_now(e);
            let v = match &s {
                None => "Off".into(),
                Some(s) if s.problem.is_some() => "There's a problem".into(),
                Some(s) if s.there >= s.of => "Up to date".into(),
                Some(s) => format!("{} of {}", show::number(s.there), show::number(s.of)),
            };
            if p.row(Ic::Copy, 1, "Spare channel", &v) {
                self.at = At::Spare;
            }
            if p.row(Ic::Gear, 7, "Check and repair", if self.checking { "Checking…" } else { "" }) {
                self.at = At::Repair;
            }
        });
        p.card(|p| {
            if p.switch(Some((Ic::Screen, 5)), "Keep running when the window is closed", &mut app.set.tray) {
                app.set_tray();
            }
            if p.switch(Some((Ic::Clock, 3)), "Start when I log in", &mut app.set.autostart) {
                app.home.set_autostart(app.set.autostart);
            }
        });
        p.card(|p| {
            if p.row(Ic::Book, 0, "Guide", "") {
                *a.dialog = Some(Dialog::Guide { page: 1 });
            }
            if crate::update::possible() {
                if p.row(Ic::Down, 2, "Check for updates", &app.update_answer()) {
                    app.look_for_update(true);
                }
                p.switch(Some((Ic::Clock, 4)), "Look for updates by itself", &mut app.set.updates);
            }
        });
        p.note(&format!("Teleshelf {}. Not made or approved by Telegram. Its rules don't allow bots as cloud storage, so it may block the bot or the channel. Keep another copy of what you can't lose.", env!("CARGO_PKG_VERSION")));
    }

    fn account(&mut self, app: &mut App, p: &mut Pane, a: &mut Around) {
        let name = app.account().map(String::from);
        if crate::account::there() {
            p.card(|p| {
                match &name {
                    Some(n) => {
                        let b = p.line("Username");
                        text(p.ui.painter(), pos2(b.right() - 16.0, b.center().y), Align2::RIGHT_CENTER, n, 13.0, W::N, p.t.link, 240.0);
                        if p.act(Ic::Pen, "Change the password, or delete the account…", false) {
                            *a.dialog = Some(Dialog::account(name.clone()));
                        }
                    }
                    None => {
                        if p.act(Ic::Person, "Sign up or log in…", false) {
                            *a.dialog = Some(Dialog::account(None));
                        }
                    }
                };
            });
            p.note(if name.is_some() { "On another device, your username and password open this shelf. How Teleshelf looks and works goes along with the account, too." } else { "With an account, another device only asks for a username and a password, and your settings go along with it." });
        }
        p.card(|p| {
            if p.act(Ic::Key, "Show the recovery key", false)
                && let Some(s) = &app.shelf
            {
                *a.dialog = Some(Dialog::Key { text: s.secrets.recovery().text() });
            }
        });
        p.note("It opens your files on any computer, even without an account. Keep it somewhere else too.");
        p.card(|p| {
            if p.act(Ic::Back, if name.is_some() { "Log out on this PC…" } else { "Remove the shelf from this PC…" }, true) {
                *a.dialog = Some(Dialog::Leave);
            }
        });
        p.note("Your files stay in the channel.");
    }

    fn passcode(&mut self, app: &mut App, p: &mut Pane, a: &mut Around) {
        let on = app.has_passcode();
        p.card(|p| {
            if p.act(Ic::Lock, if on { "Change the passcode, or turn it off…" } else { "Set a passcode…" }, false) {
                *a.dialog = Some(Dialog::Passcode(super::lock::Form::new(on)));
            }
        });
        p.note(if on { "It's asked for when Teleshelf starts, and after you lock it with Ctrl+L or the lock at the top." } else { "Nobody who uses this PC can open your shelf without it." });
        if on {
            p.title("Lock by itself");
            p.card(|p| {
                p.choose(&[(1, "After 1 minute"), (5, "After 5 minutes"), (60, "After 1 hour"), (300, "After 5 hours"), (0, "Never")], &mut app.set.lock_after);
            });
            p.note("When Teleshelf hasn't been used for that long.");
        }
    }

    fn looks(&mut self, app: &mut App, e: &Arc<Engine>, p: &mut Pane, a: &mut Around) {
        let t = p.t;
        p.title("Theme");
        p.card(|p| {
            let n = if p.w > 500.0 { 6 } else { 3 };
            let gap = 10.0;
            let w = (p.w - 32.0 - gap * (n - 1) as f32) / n as f32;
            let h = (w * 0.62).round();
            for (k, (theme, name)) in Theme::ALL.into_iter().enumerate() {
                let b = Rect::from_min_size(pos2(p.x + 16.0 + (k % n) as f32 * (w + gap), p.y + 9.0 + (k / n) as f32 * (h + 30.0)), vec2(w, h));
                let q = p.ui.interact(b.with_max_y(b.bottom() + 20.0), EId::unique(("theme", name)), Sense::click());
                named(&q, name);
                let on = app.set.theme() == theme;
                let u = p.ui.painter();
                super::looks::small(&u.with_clip_rect(b.intersect(u.clip_rect())), &colours(theme, app.set.accent), b, app.set.look);
                u.rect_stroke(b, 6.0, Stroke::new(1.0, t.edge()), StrokeKind::Inside);
                if on || q.hovered() {
                    u.rect_stroke(b.expand(2.5), 8.5, Stroke::new(2.0, if on { t.accent } else { t.accent.gamma_multiply(0.4) }), StrokeKind::Inside);
                }
                text(u, pos2(b.center().x, b.bottom() + 12.0), Align2::CENTER_CENTER, name, 12.0, if on { W::M } else { W::N }, if on { t.link } else { t.sub }, w);
                if q.hovered() {
                    p.ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                }
                if q.clicked() {
                    app.set.set_theme(theme);
                    app.restyle();
                }
            }
            p.y += 9.0 + Theme::ALL.len().div_ceil(n) as f32 * (h + 30.0) - 4.0;
            // The accent, the theme's own first.
            let y = p.y + 15.0;
            for n in 0..=ACCENTS.len() {
                let c = pos2(p.x + 30.0 + n as f32 * 36.0, y);
                let q = p.ui.interact(Rect::from_center_size(c, vec2(32.0, 32.0)), EId::unique(("accent", n)), Sense::click());
                let own = colours(app.set.theme(), 0);
                let (name, fill) = n.checked_sub(1).map_or(("The theme's own colour", own.accent), |k| (ACCENTS[k].0, if t.dark { ACCENTS[k].1 } else { ACCENTS[k].2 }));
                named(&q, name);
                p.ui.painter().circle_filled(c, 10.0, fill);
                if app.set.accent as usize == n {
                    p.ui.painter().circle_stroke(c, 13.5, Stroke::new(2.0, fill));
                } else if q.hovered() {
                    p.ui.painter().circle_stroke(c, 13.0, Stroke::new(1.0, fill));
                }
                if q.hovered() {
                    p.ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                }
                if q.clicked() {
                    app.set.accent = n as u8;
                    app.restyle();
                }
                q.on_hover_text(name);
            }
            p.y += 34.0;
        });

        p.title("Background");
        p.card(|p| {
            let gap = 10.0;
            let w = (p.w - 32.0 - gap * 2.0) / 3.0;
            let h = (w * 0.5).round();
            let own = e.background().is_some();
            for (k, (back, name)) in [(Back::Pattern, "Drawings"), (Back::Plain, "Plain"), (Back::Picture, if own { "Your picture" } else { "Choose a picture…" })].into_iter().enumerate() {
                let b = Rect::from_min_size(pos2(p.x + 16.0 + k as f32 * (w + gap), p.y + 9.0), vec2(w, h));
                let q = p.ui.interact(b.with_max_y(b.bottom() + 20.0), EId::unique(("back", k)), Sense::click());
                named(&q, name);
                let on = app.set.back == back;
                let u = p.ui.painter();
                match back {
                    Back::Pattern => paper(p.ui, b, &t),
                    Back::Plain => {
                        u.rect_filled(b, 0.0, t.chat);
                    }
                    Back::Picture => match a.back.texture(app, e, p.ui.ctx()).filter(|_| own) {
                        Some(x) => {
                            picture(u, x, b, 0.0.into());
                            u.rect_filled(b, 0.0, (if t.dark { Color32::BLACK } else { Color32::WHITE }).gamma_multiply(app.set.back_dim as f32 / 100.0));
                        }
                        None => {
                            u.rect_filled(b, 0.0, t.soft);
                            icon(u, Ic::Photo, b.center(), 26.0, t.sub);
                        }
                    },
                }
                // Round corners, by covering what's outside of them.
                let u = p.ui.painter();
                u.rect_stroke(b.expand(3.0), 9.0, Stroke::new(3.0, if t.dark { t.side } else { t.bg }), StrokeKind::Inside);
                u.rect_stroke(b, 6.0, Stroke::new(1.0, t.edge()), StrokeKind::Inside);
                if on || q.hovered() {
                    u.rect_stroke(b.expand(2.5), 8.5, Stroke::new(2.0, if on { t.accent } else { t.accent.gamma_multiply(0.4) }), StrokeKind::Inside);
                }
                text(u, pos2(b.center().x, b.bottom() + 12.0), Align2::CENTER_CENTER, name, 12.0, if on { W::M } else { W::N }, if on { t.link } else { t.sub }, w);
                if q.hovered() {
                    p.ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                }
                if q.clicked() {
                    if back == Back::Picture && !own { choose_picture(app) } else { app.set.back = back }
                }
            }
            p.y += h + 36.0;
            if app.set.back == Back::Picture && own {
                let mut dim = app.set.back_dim as f32 / 80.0;
                if p.slider(if t.dark { "Darker" } else { "Lighter" }, &mut dim).0 {
                    app.set.back_dim = (dim * 80.0).round() as u8;
                }
                p.switch(None, "Blurred", &mut app.set.back_blur);
                if p.act(Ic::Photo, "Choose another picture…", false) {
                    choose_picture(app);
                }
            }
        });
        if app.set.back == Back::Picture {
            p.note("The picture is kept on the shelf, encrypted like your files, so your other devices show it too.");
        }

        p.title("Layout");
        let h = super::looks::choose(p.ui, &t, pos2(p.x, p.y), p.w, &mut app.set.look);
        p.y += h + 14.0;
    }

    fn storage(&mut self, app: &mut App, e: &Arc<Engine>, p: &mut Pane) {
        let used = self.sums(e).0;
        p.title("On this PC");
        p.card(|p| {
            let b = p.line("Room for files");
            let was = app.set.limits.cache as f64 / 1e9;
            if let Some(n) = p.number(b, "cache", "GB", was, &mut self.cache) {
                app.set.limits.cache = (n.max(1.0) * 1e9) as u64;
            }
            p.progress((used as f32 / app.set.limits.cache.max(1) as f32).min(1.0));
        });
        p.note(&format!("{} used now. When it's full, files you haven't opened for longest go first. They stay in the channel.", show::size(used)));
        p.card(|p| {
            if p.row(Ic::Trash, 2, "Free up space on this PC", "") {
                self.at = At::Safe;
            }
            if p.row(Ic::Copy, 5, "Find duplicates", "") {
                self.at = At::Twins;
            }
        });
        p.title("Videos");
        p.card(|p| {
            p.switch(Some((Ic::Film, 1)), "Make small versions of videos", &mut app.set.limits.small);
        });
        let left = e.small_left();
        p.note(&format!("A 720p version starts at once, even when the original is too large for your connection. They're made when the PC has time for it{}. The original stays as it is.", if left > 0 { format!(", {} to go", show::number(left)) } else { String::new() }));
        p.title("Empty the trash");
        p.card(|p| {
            p.choose(&[(7, "After 7 days"), (30, "After 30 days"), (90, "After 90 days"), (0, "Never")], &mut app.set.limits.trash_days);
        });
    }

    fn free(&mut self, app: &mut App, e: &Arc<Engine>, p: &mut Pane, a: &mut Around) {
        let t = p.t;
        let mut next = None;
        let mut begin = false;
        match &self.safe {
            Safe::No | Safe::Failed(_) => {
                p.card(|p| {
                    p.say("Choose a folder, and Teleshelf looks which of its files are safe on the shelf, byte for byte. Those could be deleted on this PC.", t.ink);
                    begin = p.act(Ic::Folder, "Choose a folder…", false);
                });
                if let Safe::Failed(s) = &self.safe {
                    p.card(|p| p.say(s, t.warn));
                }
                p.note("It loads only about 20 MB: the files are read here and compared with the checksums on the shelf, Telegram is asked whether every part is there, and a few pieces are loaded as a sample. Nothing is deleted unless you say so.");
            }
            Safe::Going(task, how) => {
                let (at, step) = how.lock().clone();
                p.card(|p| {
                    let Some(at) = &at else { return p.say("Choose a folder in the window that opened.", t.sub) };
                    let (words, share) = match step {
                        Step::Looking => ("Looking through the folder…".into(), 0.0),
                        Step::Comparing(a, b) => (format!("Reading and comparing, {}", show::part_of(a, b)), 0.8 * a as f32 / b.max(1) as f32),
                        Step::Asking(a, b) => (format!("Asking Telegram for {} of {} parts", show::number(a), show::number(b)), 0.8 + 0.1 * a as f32 / b.max(1) as f32),
                        Step::Loading(a, b) => (format!("Loading a sample, {a} of {b}"), 0.9 + 0.1 * a as f32 / b.max(1) as f32),
                    };
                    p.say(&nice(at), t.ink);
                    p.progress(share);
                    p.say(&words, t.sub);
                    if p.act(Ic::Close, "Stop", false) {
                        task.abort();
                        next = Some(Safe::No);
                    }
                });
                p.ui.ctx().request_repaint_after(Duration::from_millis(200));
            }
            Safe::Done(c) => {
                let sum = |l: &[(std::path::PathBuf, u64)]| l.iter().map(|x| x.1).sum::<u64>();
                let safe: u64 = c.safe.iter().map(|f| f.size).sum();
                p.card(|p| {
                    let b = p.line(&if c.safe.is_empty() { "None of these files are on the shelf".into() } else { format!("{} safe on the shelf", show::count(c.safe.len(), "file is", "files are")) });
                    if !c.safe.is_empty() {
                        text(p.ui.painter(), pos2(b.right() - 16.0, b.center().y), Align2::RIGHT_CENTER, &show::size(safe), 13.0, W::M, t.link, 120.0);
                        if p.act(Ic::Trash, "Move them to this PC's trash…", true) {
                            *a.dialog = Some(Dialog::Sure(Sure::TrashHere(c.safe.len(), safe)));
                        }
                    }
                    if p.act(Ic::Folder, "Choose another folder…", false) {
                        begin = true;
                    }
                });
                for (l, name, why) in [(&c.missing, "Not on the shelf", "These aren't on the shelf, or not as they are here. They stay where they are."), (&c.broken, "Something is wrong with these", "They should be on the shelf, but a part is missing or damaged. Don't delete them: add them again.")] {
                    if l.is_empty() {
                        continue;
                    }
                    p.title(&format!("{name}: {}, {}", show::number(l.len()), show::size(sum(l))));
                    p.card(|p| {
                        for (at, size) in l.iter().take(40) {
                            let y = p.y + 13.0;
                            let s = text(p.ui.painter(), pos2(p.x + p.w - 16.0, y), Align2::RIGHT_CENTER, &show::size(*size), 12.5, W::N, t.sub, 90.0);
                            text(p.ui.painter(), pos2(p.x + 16.0, y), Align2::LEFT_CENTER, &at.file_name().unwrap_or_default().to_string_lossy(), 13.0, W::N, t.ink, s.left() - p.x - 28.0);
                            p.y += 26.0;
                        }
                        if l.len() > 40 {
                            p.say(&format!("and {} more", show::number(l.len() - 40)), t.sub);
                        }
                    });
                    p.note(why);
                }
            }
        }
        if let Some(n) = next {
            self.safe = n;
        }
        if begin {
            // The dialog comes first, so that stopping has something to stop.
            let how = Arc::new(Mutex::new((None, Step::default())));
            let (e, post, s) = (e.clone(), app.post.clone(), how.clone());
            let task = app.rt.spawn(async move {
                let f = match chosen_for_a_test("TELESHELF_CHOOSE_FOLDER") {
                    Some(f) => Some(f),
                    None => rfd::AsyncFileDialog::new().set_title("Which folder should be checked?").pick_folder().await.map(|f| f.path().to_path_buf()),
                };
                let Some(f) = f else { return post.send(Msg::Safe(Err(String::new()))) };
                s.lock().0 = Some(f.clone());
                post.send(Msg::Safe(e.check_folder(f, |x| s.lock().1 = x).await));
            });
            self.safe = Safe::Going(task.abort_handle(), how);
        }
    }

    fn twins(&mut self, app: &mut App, e: &Arc<Engine>, p: &mut Pane, a: &mut Around) {
        let t = p.t;
        let now = e.changes();
        if self.twins.as_ref().is_none_or(|x| x.0 != now) {
            self.twins = Some((now, e.twins()));
        }
        let l = &self.twins.as_ref().expect("just made").1;
        if l.is_empty() {
            p.card(|p| p.say("There are no duplicates on the shelf.", t.ink));
            return;
        }
        let extra: Vec<Id> = l.iter().flat_map(|g| g[1..].iter().copied()).collect();
        let size: u64 = extra.iter().map(|i| e.size(*i)).sum();
        p.card(|p| {
            let b = p.line(&show::count(extra.len(), "extra copy", "extra copies"));
            text(p.ui.painter(), pos2(b.right() - 16.0, b.center().y), Align2::RIGHT_CENTER, &show::size(size), 13.0, W::M, t.link, 120.0);
            if p.act(Ic::Trash, "Move all extra copies to the trash", true) {
                a.acts.push(Act::Trash(extra.clone()));
            }
        });
        p.note("These files hold exactly the same, whatever they're called. The one that was added first stays.");
        for g in l.iter().take(60) {
            p.card(|p| {
                for (n, id) in g.iter().enumerate() {
                    let Some((name, place, sid)) = e.look(|ix| ix.get(*id).map(|i| (i.name.clone(), if i.parent == Id::ROOT { "Quick drop".into() } else { ix.path(i.parent) }, i.content.as_ref().map_or(Id::ROOT, |c| c.sid)))) else { continue };
                    let b = Rect::from_min_size(pos2(p.x, p.y), vec2(p.w, 46.0));
                    p.y += 46.0;
                    let k = Rect::from_center_size(pos2(b.left() + 33.0, b.center().y), vec2(38.0, 38.0));
                    let kind = crate::media::kind(&name);
                    match (n == 0).then(|| a.pics.get(e, &app.rt, p.ui.ctx(), *id, sid)).flatten() {
                        Some(x) => picture(p.ui.painter(), &x, k, 6.0.into()),
                        None if n == 0 => disc(p.ui.painter(), k.center(), 36.0, show::kind_colour(kind), show::kind_icon(kind)),
                        None => icon(p.ui.painter(), Ic::Copy, k.center(), 18.0, t.sub),
                    }
                    let end = if n == 0 {
                        text(p.ui.painter(), pos2(b.right() - 16.0, b.center().y), Align2::RIGHT_CENTER, &format!("{} each", show::size(e.size(*id))), 12.5, W::N, t.sub, 120.0).left()
                    } else {
                        let r = Rect::from_center_size(pos2(b.right() - 30.0, b.center().y), vec2(32.0, 32.0));
                        if icon_button(p.ui, &t, r, Ic::Trash, "Move this one to the trash", t.sub).clicked() {
                            a.acts.push(Act::Trash(vec![*id]));
                        }
                        r.left()
                    };
                    let x = b.left() + 62.0;
                    text(p.ui.painter(), pos2(x, b.center().y - 8.5), Align2::LEFT_CENTER, &name, 13.0, W::M, t.ink, end - x - 10.0);
                    text(p.ui.painter(), pos2(x, b.center().y + 9.0), Align2::LEFT_CENTER, &place, 12.0, W::N, t.sub, end - x - 10.0);
                }
            });
        }
        if l.len() > 60 {
            p.note(&format!("And {} more.", show::number(l.len() - 60)));
        }
    }

    fn speed(&mut self, app: &mut App, p: &mut Pane) {
        p.card(|p| {
            let l = &mut app.set.limits;
            let b = p.line("Upload no faster than");
            if let Some(n) = p.number(b, "up", "MB/s", l.up as f64 / 1e6, &mut self.up) {
                l.up = (n * 1e6) as u64;
            }
            let b = p.line("Download no faster than");
            if let Some(n) = p.number(b, "down", "MB/s", l.down as f64 / 1e6, &mut self.down) {
                l.down = (n * 1e6) as u64;
            }
        });
        p.note("Leave them empty to use all there is.");
    }

    fn folder(&mut self, app: &mut App, p: &mut Pane) {
        use super::setup::WINFSP;
        p.card(|p| {
            let mut on = app.set.folder_on;
            if p.switch(None, "Show the shelf as a folder", &mut on) {
                app.set.folder_on = on;
                app.mount();
            }
            if on {
                p.say(&nice(&app.set.folder), p.t.sub);
                if p.act(Ic::Folder, "Put it somewhere else…", false) {
                    let post = app.post.clone();
                    app.rt.spawn(async move {
                        if let Some(f) = rfd::AsyncFileDialog::new().set_title("Where should the Teleshelf folder be?").pick_folder().await {
                            // In the chosen place, not instead of it.
                            let p = f.path();
                            let own = p.file_name().is_some_and(|n| n == "Teleshelf");
                            post.send(Msg::Folder(if own { p.into() } else { p.join("Teleshelf") }));
                        }
                    });
                }
            }
        });
        if let Some(w) = app.shelf.as_ref().and_then(|s| s.mount_problem.clone()) {
            p.card(|p| {
                p.say(&w, p.t.warn);
                if !crate::mount::there() && p.act(Ic::Get, "Get WinFsp…", false) {
                    super::open_outside(WINFSP);
                }
                if p.act(Ic::Retry, "Try again", false) {
                    app.mount();
                }
            });
        }
        if cfg!(windows) {
            // Its license asks for these words.
            p.note("Made possible by WinFsp - Windows File System Proxy, Copyright (C) Bill Zissimopoulos, https://github.com/winfsp/winfsp");
        }
        p.note("Every program can open and save files there. They're fetched when they're needed.");
    }

    fn backups(&mut self, app: &mut App, e: &Arc<Engine>, p: &mut Pane) {
        let t = p.t;
        p.card(|p| {
            for b in e.backups() {
                let mut about = match &b.problem {
                    Some(p) => p.clone(),
                    None if !b.looked && b.last == 0 => "Not looked at yet".into(),
                    None if b.pace != Pace::Always && b.last > 0 => {
                        let d = show::day(b.last, crate::model::now());
                        let d = if d == "Today" || d == "Yesterday" { d.to_lowercase() } else { d };
                        format!("{}, last synced {d} at {}", show::count(b.files as usize, "file", "files"), show::local(b.last).clock())
                    }
                    None => show::count(b.files as usize, "file", "files"),
                };
                if b.bad > 0 {
                    about += &format!(", {} can't be read", show::number(b.bad as usize));
                }
                let r = Rect::from_min_size(pos2(p.x, p.y), vec2(p.w, 48.0));
                p.y += 48.0;
                p.sign(r, Ic::Folder, COLOURS[0]);
                let w = p.w - WORDS - 184.0;
                text(p.ui.painter(), pos2(r.left() + WORDS, r.center().y - 9.0), Align2::LEFT_CENTER, &nice(&b.path), 13.5, W::M, t.ink, w);
                text(p.ui.painter(), pos2(r.left() + WORDS, r.center().y + 9.0), Align2::LEFT_CENTER, &about, 12.5, W::N, if b.problem.is_some() { t.warn } else { t.sub }, w);
                // How often, with what else can be done.
                let m = Rect::from_min_size(pos2(r.right() - 16.0 - 116.0, r.center().y - 15.0), vec2(116.0, 30.0));
                let q = button_at(p.ui, &t, m, "", Kind::Soft, true);
                named(&q, &format!("How often: {}", b.pace.name()));
                text(p.ui.painter(), pos2(m.left() + 12.0, m.center().y), Align2::LEFT_CENTER, b.pace.name(), 13.0, W::M, t.ink, 84.0);
                icon(p.ui.painter(), Ic::Chevron, pos2(m.right() - 15.0, m.center().y), 12.0, t.sub);
                let (mut pace, mut stop) = (None, false);
                egui::Popup::menu(&q).show(|ui| {
                    for (v, name) in Pace::ALL {
                        if choice(ui, &t, name, v == b.pace, None, MENU) {
                            pace = Some(v);
                            ui.close();
                        }
                    }
                    gap(ui, &t);
                    stop = item(ui, &t, Ic::Close, "Stop syncing");
                });
                if let Some(v) = pace.filter(|v| *v != b.pace) {
                    e.set_pace(&b.path, v);
                }
                let s = Rect::from_min_size(pos2(m.left() - 38.0, m.top()), vec2(32.0, 30.0));
                if icon_button(p.ui, &t, s, Ic::Sync, "Sync now", t.sub).clicked() {
                    e.sync_now(&b.path);
                    if !e.is_ready() {
                        app.say("It starts as soon as the shelf is connected.");
                    }
                }
                if stop {
                    e.stop_backup(&b.path);
                    app.say(format!("{} isn't synced any more. What's on the shelf stays there.", b.path.file_name().unwrap_or_default().to_string_lossy()));
                }
            }
            if p.act(Ic::Plus, "Add a folder…", false) {
                let post = app.post.clone();
                app.rt.spawn(async move {
                    if let Some(f) = rfd::AsyncFileDialog::new().set_title("Which folder should be kept synced?").pick_folder().await {
                        post.send(Msg::Backup(f.path().into()));
                    }
                });
            }
        });
        p.note("What's new or changed in these folders goes up by itself, as often as you choose. If the PC is off at that time, it's done at the next start. Files you delete on this PC stay on the shelf. Everything else you add is copied once.");
        p.card(|p| {
            if p.switch(None, &format!("Right-click menu in {}", crate::os::FILE_MANAGER), &mut app.set.menu) {
                app.home.set_menu(app.set.menu);
            }
        });
        p.note(&format!("“{}”: files or folders go up as they are now. “{}”: a folder goes up, and later whatever changes in it.", crate::home::ONCE, crate::home::SYNCED));
    }

    fn spare(&mut self, app: &mut App, e: &Arc<Engine>, p: &mut Pane, a: &mut Around) {
        let t = p.t;
        if let Some(s) = self.spare_now(e) {
            p.card(|p| {
                let b = p.line(if s.title.is_empty() { "Your spare channel" } else { &s.title });
                let v = if s.of == 0 { String::new() } else { format!("{} of {}", show::number(s.there), show::number(s.of)) };
                text(p.ui.painter(), pos2(b.right() - 16.0, b.center().y), Align2::RIGHT_CENTER, &v, 13.0, W::N, t.link, 160.0);
                p.progress(if s.of == 0 { 1.0 } else { s.there as f32 / s.of as f32 });
                match &s.problem {
                    Some(w) => p.say(w, t.warn),
                    None if s.there < s.of => p.say("Telegram is copying your files there. Nothing goes up twice.", t.sub),
                    None => p.say("Everything is there, too.", t.sub),
                }
            });
            p.note("New files are copied as they go up, and what you delete for good is deleted there too. A few times an hour the list of files follows.");
            p.card(|p| {
                if p.act(Ic::Move, "Go on with the spare channel…", true) {
                    *a.dialog = Some(Dialog::Sure(Sure::ToSpare(s.title.clone(), s.of - s.there.min(s.of))));
                }
            });
            p.note("For when your main channel is lost: the spare one becomes your shelf, with the same recovery key.");
            p.card(|p| {
                if p.act(Ic::Close, "Stop copying…", true) {
                    *a.dialog = Some(Dialog::Sure(Sure::NoSpare(s.title.clone())));
                }
            });
            return;
        }
        p.card(|p| {
            p.say("A second private channel with a copy of everything. If Telegram ever takes the first one, you go on with the second.", t.ink);
            for (n, s) in ["In Telegram, make another private channel.", &format!("Add {} to it as an admin that may post, edit and delete messages.", if app.set.bot.is_empty() { "your bot".into() } else { format!("@{}", app.set.bot) }), "Click the button below, then write any message in the new channel."].iter().enumerate() {
                let c = pos2(p.x + 29.0, p.y + 14.0);
                p.ui.painter().circle_filled(c, 10.0, t.button);
                text(p.ui.painter(), c, Align2::CENTER_CENTER, &(n + 1).to_string(), 12.0, W::M, Th::ON, 20.0);
                let g = para(p.ui.painter(), pos2(p.x + WORDS, p.y + 5.0), s, 13.0, W::N, t.ink, p.w - WORDS - 16.0);
                p.y += g.height() + 13.0;
            }
        });
        let mut next = None;
        match &self.seek {
            Seek::Found(c) => p.card(|p| {
                p.line(&format!("Found \"{}\"", c.title));
                if p.act(Ic::Copy, "Copy everything there", false) {
                    e.set_spare(Some((c.id, c.title.clone())));
                    app.unsaved = true;
                    next = Some(Seek::No);
                }
                if p.act(Ic::Close, "That's not the one", false) {
                    next = Some(Seek::No);
                }
            }),
            Seek::Listening(task) => p.card(|p| {
                p.say("Listening. Write a message in the new channel now…", t.link);
                if p.act(Ic::Close, "Stop", false) {
                    task.abort();
                    next = Some(Seek::No);
                }
            }),
            s => {
                p.card(|p| {
                    if let Seek::Failed(w) = s {
                        p.say(w, t.warn);
                    }
                    if p.act(Ic::Search, "Find the new channel", false) {
                        next = Some(Seek::Listening(listen(app)));
                    }
                });
            }
        }
        if let Some(n) = next {
            self.seek = n;
            self.spare = None;
        }
    }

    fn repair(&mut self, app: &mut App, e: &Arc<Engine>, p: &mut Pane) {
        let t = p.t;
        p.card(|p| {
            if self.checking {
                p.say("Asking Telegram for every file…", t.sub);
            } else if p.act(Ic::Search, "Check all files", false) {
                self.checking = true;
                self.result = None;
                let (e, post) = (e.clone(), app.post.clone());
                app.rt.spawn(async move {
                    let r = e.verify(|_, _| {}).await.map_err(|e| e.to_string());
                    post.send(Msg::Checked(r));
                });
            }
            if let Some(s) = &self.result {
                p.say(s, t.link);
            }
        });
        p.note("Looks whether every part of every file is still in the channel. Nothing is loaded.");
        p.card(|p| {
            if self.unlocking {
                p.say("Unlocking…", t.sub);
            } else if p.act(Ic::Lock, "Unlock parts you downloaded yourself…", false)
                && let Some(s) = &app.shelf
            {
                self.unlocking = true;
                unlock(&app.rt, app.post.clone(), s.secrets.recovery());
            }
            if let Some(s) = &self.parts {
                p.say(s, t.link);
            }
        });
        p.note("If Teleshelf can't reach the channel but you can, download the parts in Telegram and choose them here.");
    }
}

/// Waits for a message in another channel, and looks whether the bot may do
/// there what it needs to.
fn listen(app: &App) -> AbortHandle {
    let (post, tg, main) = (app.post.clone(), app.shelf.as_ref().and_then(|s| s.tg.clone()), app.set.channel);
    app.rt
        .spawn(async move {
            let Some(tg) = tg else {
                // The pretend channel has a pretend spare.
                tokio::time::sleep(Duration::from_secs(2)).await;
                return post.send(Msg::Spare(Ok(Channel { id: 777, title: "Pretend spare".into() })));
            };
            let r = async {
                let c = tg.hear_channel(Some(main)).await?;
                tg.spare_open(c.id).await
            };
            post.send(Msg::Spare(r.await.map_err(|e| match e {
                crate::tg::Error::Trouble(crate::tg::Trouble::NoRights) => "The bot is in that channel, but may not do enough. Let it post, edit and delete messages, then try again.".into(),
                crate::tg::Error::Trouble(crate::tg::Trouble::NoChannel) => "The bot can't open that channel. Add it as an admin first.".into(),
                e => e.to_string(),
            })));
        })
        .abort_handle()
}

/// On a screen nobody sees, no window to choose files can be used.
pub fn chosen_for_a_test(_what: &str) -> Option<PathBuf> {
    #[cfg(debug_assertions)]
    return std::env::var_os(_what).map(PathBuf::from);
    #[cfg(not(debug_assertions))]
    None
}

fn choose_picture(app: &App) {
    let post = app.post.clone();
    app.rt.spawn(async move {
        let f = if let Some(f) = chosen_for_a_test("TELESHELF_CHOOSE_PICTURE") {
            f
        } else {
            let Some(f) = rfd::AsyncFileDialog::new().set_title("Choose a background").add_filter("Pictures", &["jpg", "jpeg", "png", "webp", "avif", "heic", "bmp", "gif", "jxl"]).pick_file().await else { return };
            f.path().to_path_buf()
        };
        let r = tokio::task::spawn_blocking(move || prepare(&std::fs::read(f).ok()?)).await.ok().flatten();
        post.send(Msg::Behind(r));
    });
}

/// Asks for parts and a place, and puts the files together.
pub fn unlock(rt: &tokio::runtime::Handle, post: super::Post, key: crate::crypto::RecoveryKey) {
    rt.spawn(async move {
        let Some(l) = rfd::AsyncFileDialog::new().set_title("Choose the parts you downloaded").pick_files().await else { return post.send(Msg::Parts("Nothing was chosen.".into())) };
        let Some(to) = rfd::AsyncFileDialog::new().set_title("Where should the files go?").pick_folder().await else { return post.send(Msg::Parts("Nothing was chosen.".into())) };
        let l: Vec<_> = l.into_iter().map(|f| f.path().to_path_buf()).collect();
        let to = to.path().to_path_buf();
        let s = tokio::task::spawn_blocking(move || match crate::parts::unlock(&l, &key, &to) {
            Err(e) => format!("That didn't work: {e}"),
            Ok(u) => {
                let mut s = if u.files.is_empty() { String::new() } else { format!("{} in {}. ", show::count(u.files.len(), "file is now", "files are now"), nice(&to)) };
                for (n, p) in u.missing.iter().take(3) {
                    let p: Vec<String> = p.iter().map(|p| p.to_string()).collect();
                    s += &format!("{n} still needs part {}. ", p.join(", "));
                }
                if !u.damaged.is_empty() {
                    s += &format!("{} damaged. ", show::count(u.damaged.len(), "file is", "files are"));
                }
                if u.foreign > 0 {
                    s += &format!("{} not part of this shelf.", show::count(u.foreign, "of them is", "of them are"));
                }
                s
            }
        })
        .await
        .unwrap_or_default();
        post.send(Msg::Parts(s));
    });
}
