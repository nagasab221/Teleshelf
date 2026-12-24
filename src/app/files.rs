//! The shelf: folders on the left like chats, what's in them on the right.

#[path = "album.rs"]
mod album;
#[path = "cloud.rs"]
mod cloud;

use super::dialogs::Dialog;
use super::pictures::Pictures;
use super::prefs::Prefs;
use super::theme::*;
use super::viewer::Viewer;
use super::widgets::*;
use super::{App, show};
use crate::engine::{Engine, Going2, Marks, Pace, Peek, Transfer, Way};
use crate::home::{Look, SortBy as Col, View};
use crate::media::{self, Kind as Sort};
use crate::model::{Facts, Id, Item, now};
use eframe::egui::{self, Align2, Color32, CornerRadius, Id as EId, Key, Modifiers, Painter, Rect, Response, Sense, Stroke, StrokeKind, Ui, pos2, vec2};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::time::{Duration, Instant};
use album::Part;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Page {
    #[default]
    Shelf,
    Only(Pile),
    /// What was added last, wherever it is. Only in the cloud look.
    Recent,
    Trash,
    Transfers,
    Prefs,
}

/// What's under way.
struct Doing {
    head: String,
    /// How far it is, if it isn't about files.
    share: Option<f32>,
    bad: bool,
    /// It isn't about files: no connection, say.
    trouble: bool,
    ready: bool,
    moves: bool,
    /// Files only come, and none go.
    down: bool,
    left: usize,
    failed: usize,
    /// Files that are done.
    gone: usize,
    done: u64,
    all: u64,
}

impl Doing {
    fn share_of_all(&self) -> f32 {
        if self.all > 0 { (self.done as f32 / self.all as f32).clamp(0.0, 1.0) } else { 0.0 }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Pile {
    Video,
    Photos,
    Docs,
    Music,
}

impl Pile {
    fn has(self, k: Sort) -> bool {
        match self {
            Pile::Video => k == Sort::Video,
            Pile::Photos => k == Sort::Picture,
            Pile::Docs => matches!(k, Sort::Document | Sort::Code),
            Pile::Music => k == Sort::Sound,
        }
    }
    fn name(self) -> &'static str {
        match self {
            Pile::Video => "Videos",
            Pile::Photos => "Photos",
            Pile::Docs => "Documents",
            Pile::Music => "Music",
        }
    }
}

/// A file or folder, with all that's needed to draw it.
#[derive(Clone)]
pub struct Row {
    pub id: Id,
    pub name: String,
    pub dir: bool,
    pub kind: Sort,
    pub size: u64,
    pub added: i64,
    pub modified: i64,
    pub trashed: i64,
    /// One of the favourites.
    pub loved: bool,
    pub sid: Id,
    pub parts: u32,
    pub facts: Facts,
    /// The folder it's in, where that isn't obvious.
    pub place: String,
    pub look: (Color32, Ic),
}

impl Row {
    fn new(p: &Peek, i: &Item, place: bool) -> Row {
        let c = p.content(i.id);
        let kind = media::kind(&i.name);
        Row {
            id: i.id,
            name: i.name.clone(),
            dir: i.is_dir(),
            kind,
            size: c.map_or(0, |c| c.size),
            added: i.added,
            modified: i.modified,
            trashed: i.trashed,
            loved: i.pinned && !i.is_dir(),
            sid: c.map_or(Id::ROOT, |c| c.sid),
            parts: c.map_or(0, |c| c.part_count()),
            facts: c.map(|c| c.facts).unwrap_or_default(),
            place: if place && i.parent != Id::ROOT { p.index().path(i.parent) } else { String::new() },
            look: if i.is_dir() { show::folder(i) } else { (show::kind_colour(kind), show::kind_icon(kind)) },
        }
    }
    /// Its first page can be shown.
    pub fn is_page(&self) -> bool {
        !self.dir && media::has_pages(&self.name)
    }
    /// Can be put on the clipboard and the desktop as a picture.
    pub fn is_picture(&self) -> bool {
        !self.dir && self.kind == Sort::Picture && !self.name.to_lowercase().ends_with(".svg")
    }
    pub fn is_media(&self) -> bool {
        !self.dir && matches!(self.kind, Sort::Picture | Sort::Video)
    }
}

/// Desktops keep their own trash in the folder; it's not for looking at.
fn hidden(i: &Item) -> bool {
    i.parent == Id::ROOT && i.is_dir() && i.name.starts_with(".Trash-")
}

/// What's in a folder and everything below it.
#[derive(Clone, Default)]
struct Sum {
    files: usize,
    size: u64,
    last: (i64, String),
    waiting: usize,
    failed: usize,
}

#[derive(Default)]
struct Sums {
    of: HashMap<Id, Sum>,

}

/// How much is in the folders.
fn weigh(rows: &mut [Row], sums: &Sums) {
    for r in rows.iter_mut().filter(|r| r.dir) {
        let s = sums.of.get(&r.id);
        (r.size, r.parts) = s.map_or((0, 0), |s| (s.size, s.files as u32));
    }
}

fn sums(e: &Engine) -> Sums {
    e.peek(|p| {
        let ix = p.index();
        let waiting: HashMap<Id, bool> = p.waiting().collect();
        let mut out = Sums::default();
        // Where a folder's files count, worked out once.
        let mut above: HashMap<Id, Option<Vec<Id>>> = HashMap::new();
        for i in ix.all().filter(|i| !i.is_dir() && i.trashed == 0) {
            let up = above.entry(i.parent).or_insert_with(|| {
                let c = ix.chain(i.parent);
                (!c.iter().any(|x| x.trashed != 0 || hidden(x))).then(|| c.iter().map(|x| x.id).collect())
            });
            let Some(up) = up else { continue };
            let own = [Id::ROOT];
            // Files that lie in no folder count for the quick drop.
            let list = if up.is_empty() { &own[..] } else { &up[..] };
            for f in list {
                let s = out.of.entry(*f).or_default();
                s.files += 1;
                s.size += p.content(i.id).map_or(0, |c| c.size);
                if i.added >= s.last.0 {
                    s.last = (i.added, i.name.clone());
                }
                match waiting.get(&i.id) {
                    Some(true) => s.failed += 1,
                    Some(false) => s.waiting += 1,
                    None => {}
                }
            }
        }
        out
    })
}

/// Something to be done after drawing.
pub enum Act {
    Go(Id),
    /// Shows a file in the folder it's in.
    Find(Id),
    Open(Id),
    Pick(Id, bool),
    /// Chooses all of these too, or none of them any more.
    PickAll(Vec<Id>, bool),
    Only(Id),
    Reveal(Id),
    /// In the program meant for it.
    Outside(Id),
    Copy(Vec<Id>),
    /// Files onto the clipboard.
    Clip(Vec<Id>),
    /// Goes through a synced folder now.
    SyncNow(std::path::PathBuf),
    /// A picture onto the clipboard, as a picture and as a file.
    ClipPicture(Id),
    ClipName(Id),
    /// Adds what's on the clipboard.
    Paste,
    Wallpaper(Id),
    Keep(Vec<Id>, bool),
    Free(Vec<Id>),
    Rename(Id),
    Look(Id),
    Pin(Id, bool),
    Move(Vec<Id>),
    MoveTo(Vec<Id>, Id),
    Trash(Vec<Id>),
    Restore(Vec<Id>),
    Purge(Vec<Id>),
    Retry(Id),
    Pause(Id, bool),
    DropGet(u64),
    Unkeep(Id),
    NewFolder,
    AddFiles,
    AddFolder,
    /// Files that are in Telegram already.
    FromTelegram,
    /// Sends files again, encrypted, that came from other chats.
    Seal(Vec<Id>),
    DontSeal(Id),
    Page(Page),
    /// Among the favourites, or no longer.
    Love(Vec<Id>, bool),
    /// Asks for the album.
    ToAlbum(Vec<Id>),
    /// Asks whether a folder should be kept synced with one here.
    Sync(Id),
    Unsync(std::path::PathBuf),
    AddTo(Vec<Id>, Id),
    TakeOut(Vec<Id>, Id),
    NewAlbum(Vec<Id>),
    NoAlbum(Id, String),
    Twins,
}

/// One piece of the chat, or one line of the wall.
struct Cell {
    y: f32,
    h: f32,
    what: What,
}

enum What {
    Day(String),
    File(usize),
    /// A single picture or film, this large.
    One(usize, egui::Vec2),
    Album(Vec<usize>),
    /// Pictures side by side: which, where, how wide.
    Tiles(Vec<(usize, f32, f32)>),
    /// A month, and which rows are in it.
    Head(String, std::ops::Range<usize>),
}

#[derive(PartialEq, Clone, Default)]
struct Key2 {
    changes: u64,
    at: Option<Id>,
    page: Page,
    search: String,
    sort: Option<(u8, bool)>,
    cloud: bool,
    part: Part,
}

#[derive(Default)]
pub struct Files {
    at: Id2,
    pub page: Page,
    search: String,
    sel: HashSet<Id>,
    /// Choosing several: a click chooses instead of opening.
    picking: bool,
    anchor: Option<Id>,
    sort: Option<(Col, bool)>,
    /// Which place that's for.
    sort_for: Option<String>,
    /// When it was last checked which originals are there.
    looked: Option<Instant>,
    /// The places one was at, and which of them is shown.
    trail: Vec<(Page, Part, Id)>,
    trail_at: usize,
    /// Letters typed one after the other, to go to a file.
    typed: (String, Option<Instant>),
    /// Whether egui told of the V that's held down, and when Ctrl was last
    /// held.
    told_v: bool,
    ctrl: Option<Instant>,
    /// The size of the photos was changed, and has to be saved.
    zoomed: Option<Instant>,
    near_seen: u64,
    /// Folders on the shelf that are synced, and with which ones here.
    synced: Vec<(Id, std::path::PathBuf)>,
    /// The track that's on, and whether it plays.
    tune: Option<(Id, bool)>,
    rows: Vec<Row>,
    key: Key2,
    built: Option<Instant>,
    cells: Vec<Cell>,
    cells_for: (u64, View, i32),
    turn: u64,
    sums: Arc<parking_lot::Mutex<Arc<Sums>>>,
    sums_key: Option<u64>,
    weighed: Option<Arc<Sums>>,
    sums_at: Option<Instant>,
    sums_busy: Arc<AtomicBool>,
    moving: HashMap<Id, Transfer>,
    transfers: Vec<Transfer>,
    moving_at: Option<Instant>,
    /// The one that's shown at the bottom, and since when.
    current: Option<(Instant, Transfer)>,
    pub pics: Pictures,
    back: super::backdrop::Backdrop,
    face: super::face::Face,
    pub dialog: Option<Dialog>,
    viewer: Option<Viewer>,
    pub prefs: Prefs,
    dragging: Option<Vec<Id>>,
    drop_on: Option<Id>,
    scroll_to: Option<Id>,
    acts: Vec<Act>,
    facts: Option<(u64, Id, FolderFacts)>,
    facts_new: Arc<parking_lot::Mutex<Option<(u64, Id, FolderFacts)>>>,
    facts_busy: bool,
    drawer: bool,
    /// Whether it looks like a cloud drive.
    cloud: bool,
    tree: cloud::Tree,
    lately: Vec<Row>,
    /// The speed that's shown, and since when.
    pace: Option<(Instant, f64)>,
    /// All photos or videos, the favourites, or an album.
    part: Part,
    albums: (u64, Vec<album::Short>),
    /// The month to scroll to.
    jump: Option<String>,
    /// Scroll all the way down.
    to_newest: bool,
}

#[derive(Clone, Default)]
struct FolderFacts {
    kinds: Vec<(Sort, usize)>,
    here: u64,
    kept: bool,
    stills: Vec<Row>,
}

/// The root when nothing else is chosen.
#[derive(Clone, Copy, PartialEq)]
struct Id2(Id);
impl Default for Id2 {
    fn default() -> Self {
        Id2(Id::ROOT)
    }
}

const BUBBLE: f32 = 420.0;
const MEDIA: f32 = 340.0;
/// The bars at the top of all parts.
pub const HEAD: f32 = 54.0;
/// A folder on the left.
const LINE: f32 = 60.0;

impl Files {
    pub fn folder(&self) -> Id {
        if self.page == Page::Shelf { self.at.0 } else { Id::ROOT }
    }
    /// How many files aren't in the channel yet.
    pub fn left(&self) -> usize {
        self.moving.len()
    }
    pub fn new_window(&mut self) {
        self.drawer = false;
        self.pics.new_window();
        self.back.new_window();
        self.face.new_window();
        self.viewer = None;
        self.sel.clear();
    }
    /// The window is locked: what's open in front of the files goes.
    pub fn cover(&mut self) {
        self.drawer = false;
        self.viewer = None;
        self.dialog = None;
        self.dragging = None;
        self.sel.clear();
    }
    /// Something's open that shouldn't be closed under one's hands.
    pub fn busy(&self) -> bool {
        self.viewer.is_some() || self.dialog.is_some() || self.dragging.is_some()
    }
    /// What lies in no folder: its name and picture.
    pub fn top(&self) -> (&'static str, Ic) {
        (self.top_name(), if self.cloud { Ic::Home } else { Ic::Drop })
    }
    fn update_card(&mut self, app: &mut App, e: &Engine, ui: &mut Ui, r: Rect) -> f32 {
        let (y, news) = app.draw_update(ui, r);
        if news {
            self.dialog = Some(Dialog::News);
        }
        self.stray_card(app, e, ui, r.with_max_y(y))
    }
    /// Files were passed on to the channel. Returns where it begins.
    fn stray_card(&mut self, app: &mut App, e: &Engine, ui: &mut Ui, side: Rect) -> f32 {
        let n = e.stray_count();
        if n == 0 || side.height() < 260.0 {
            return side.bottom();
        }
        let t = app.t;
        let r = Rect::from_min_max(pos2(side.left() + 8.0, side.bottom() - 84.0), side.max - vec2(8.0, 8.0));
        ui.interact(r, EId::unique("strays"), Sense::click());
        ui.painter().rect(r, 11.0, mix(t.side, t.accent, if t.dark { 0.13 } else { 0.10 }), Stroke::new(1.0, mix(t.side, t.accent, 0.35)), StrokeKind::Inside);
        icon(ui.painter(), Ic::Plane, pos2(r.left() + 20.0, r.top() + 18.0), 16.0, t.link);
        text(ui.painter(), pos2(r.left() + 34.0, r.top() + 18.0), Align2::LEFT_CENTER, &format!("{} from Telegram", show::count(n, "file", "files")), 13.0, W::M, t.ink, r.width() - 66.0);
        if icon_button(ui, &t, Rect::from_center_size(pos2(r.right() - 17.0, r.top() + 18.0), vec2(26.0, 26.0)), Ic::Close, "Leave in the channel", t.sub).clicked() {
            e.leave_strays(&e.strays().iter().map(|s| s.msg).collect::<Vec<_>>());
            app.say(if n == 1 { "It stays in the channel." } else { "They stay in the channel." });
        }
        let b = Rect::from_min_max(pos2(r.left() + 10.0, r.bottom() - 40.0), pos2(r.right() - 10.0, r.bottom() - 10.0));
        if button_at(ui, &t, b, "Add to the shelf…", Kind::Main, true).clicked() {
            self.acts.push(Act::FromTelegram);
        }
        r.top() - 4.0
    }
    /// A film is running.
    pub fn playing(&self) -> bool {
        self.viewer.as_ref().is_some_and(Viewer::playing)
    }
    #[cfg(debug_assertions)]
    pub fn says(&self) -> String {
        self.viewer.as_ref().map(Viewer::says).unwrap_or_default()
    }
    pub fn viewed(&mut self, ctx: &egui::Context, id: Id, img: Option<egui::ColorImage>) {
        if let Some(v) = &mut self.viewer {
            v.got(ctx, id, img);
        }
    }

    pub fn draw(&mut self, app: &mut App, ui: &mut Ui, whole: Rect) {
        let Some(s) = &app.shelf else { return };
        let e = s.engine.clone();
        self.pics.frame(ui.ctx());
        self.tune = app.music.as_ref().and_then(|m| Some((m.seen()?.id, m.is_playing())));
        let (full, foot) = whole.split_top_bottom_at_y(whole.bottom() - if self.tune.is_some() { super::music::TALL } else { 0.0 });
        if self.cloud != (app.set.look == Look::Cloud) {
            self.cloud = !self.cloud;
            self.facts = None;
        }
        if !self.cloud && self.page == Page::Recent {
            self.page = Page::Shelf;
        }
        self.refresh(app, &e, ui.ctx());
        self.remember();
        self.picking &= !self.sel.is_empty();
        let t = app.t;

        let rail = Rect::from_min_max(full.min, pos2(full.left() + cloud::RAIL, full.bottom()));
        let list_w = if full.width() < 960.0 { 236.0 } else { 300.0 };
        let mut side = Rect::from_min_max(rail.right_top(), pos2(rail.right() + list_w, full.bottom()));
        if self.cloud {
            side.max.x = rail.right() + cloud::side(app.set.side, full.width(), app.set.about);
        }
        let about = app.set.about && full.width() >= 1000.0 && !matches!(self.page, Page::Prefs | Page::Transfers) && self.search.is_empty();
        let mut main = Rect::from_min_max(side.right_top(), full.max);
        let info = about.then(|| {
            let r = Rect::from_min_max(pos2(full.right() - 252.0, full.top()), full.max);
            main.max.x = r.left();
            r
        });
        let live = self.dialog.is_none() && self.viewer.is_none() && !self.drawer;
        let p = ui.painter().clone();
        p.rect_filled(rail, 0.0, t.rail);
        p.rect_filled(side, 0.0, if self.cloud && t.dark { mix(t.side, t.rail, 0.5) } else { t.side });
        self.drop_on = None;
        ui.scope(|ui| {
            if !live {
                ui.disable();
            }
            // Disabled things fade; behind a window they needn't.
            ui.style_mut().visuals.disabled_alpha = 1.0;
            if self.cloud {
                self.places(app, &e, ui, rail);
                self.folders(app, &e, ui, side);
            } else {
                self.rail(app, ui, rail);
                self.side(app, &e, ui, side);
            }
            if self.page == Page::Prefs {
                let mut prefs = std::mem::take(&mut self.prefs);
                prefs.draw(app, &e, ui, main, &mut super::prefs::Around { face: &mut self.face, dialog: &mut self.dialog, pics: &mut self.pics, back: &mut self.back, acts: &mut self.acts });
                self.prefs = prefs;
            } else {
                self.back.draw(app, &e, ui, main);
                self.main(app, &e, ui, main);
            }
            if let Some(r) = info {
                self.about(app, &e, ui, r);
            }
            if self.cloud {
                cloud::edge(app, ui, side);
            }
            if self.tune.is_some() {
                self.music_bar(app, &e, ui, foot);
            }
        });
        if t.dark {
            p.vline(main.left(), full.y_range(), Stroke::new(1.0, if self.cloud { t.edge() } else { t.rail }));
            p.vline(main.right(), full.y_range(), Stroke::new(1.0, t.rail));
        } else {
            p.vline(main.left(), full.y_range(), Stroke::new(1.0, t.line));
            p.vline(main.right(), full.y_range(), Stroke::new(1.0, t.line));
        }
        self.drag(app, ui);
        #[cfg(target_os = "linux")]
        if app.dnd.as_ref().is_some_and(|d| d.hovering()) || ui.ctx().input(|i| !i.raw.hovered_files.is_empty()) {
            self.drop_sign(&e, ui, main, &t);
        }
        if live {
            self.keys(app, &e, ui.ctx());
        }
        if let Some(v) = &mut self.viewer {
            // A menu is closed by the same keys.
            v.quiet = self.dialog.is_some() || egui::Popup::is_any_open(ui.ctx());
        }
        if let Some(mut v) = self.viewer.take()
            && v.draw(app, &e, ui, whole, &mut self.pics, &mut self.acts)
        {
            self.viewer = Some(v);
        }
        self.drawer(app, &e, ui, whole);
        for a in std::mem::take(&mut self.acts) {
            self.act(app, &e, a);
        }
        if let Some(mut d) = self.dialog.take()
            && d.draw(app, &e, ui, whole, self)
        {
            self.dialog = Some(d);
        }
    }

    // ---- what's there ----

    fn refresh(&mut self, app: &App, e: &Arc<Engine>, ctx: &egui::Context) {
        let changes = e.changes();
        self.refresh_albums(e);
        // The folder may be gone.
        if self.at.0 != Id::ROOT && e.look(|ix| !ix.is_dir(self.at.0) || ix.in_trash(self.at.0)) {
            self.at = Id2::default();
        }
        // An average that changes slowly, so that it can be read.
        if self.pace.is_none_or(|p| p.0.elapsed() > Duration::from_secs(3)) {
            let new = (e.up.speed() + e.down.speed()) as f64;
            let old = self.pace.map(|p| p.1).filter(|p| *p > 1000.0 && new > 0.0);
            self.pace = Some((Instant::now(), old.map_or(new, |p| p * 0.7 + new * 0.3)));
        }
        if self.moving_at.is_none_or(|m| m.elapsed() > Duration::from_millis(180)) {
            self.moving_at = Some(Instant::now());
            self.transfers = e.transfers();
            self.synced = e.backups().into_iter().map(|b| (b.folder, b.path)).collect();
            self.moving = self.transfers.iter().filter(|t| t.kind == Way::Up).map(|t| (t.id, t.clone())).collect();
        }
        let place = self.sort_place();
        if place != self.sort_for {
            self.sort = place.as_ref().and_then(|p| app.set.sorts.get(p)).copied();
            self.sort_for = place;
        }
        let key = Key2 { changes, at: Some(self.at.0), page: self.page, search: self.search.trim().to_lowercase(), cloud: self.cloud, part: self.part, sort: self.sort.map(|(c, d)| (c as u8, d)) };
        let same_place = Key2 { changes: self.key.changes, ..key.clone() } == self.key;
        // Large folders aren't gone through again at every step of an upload.
        let pause = Duration::from_millis((self.rows.len() / 40).min(700) as u64);
        if key != self.key && (!same_place || self.built.is_none_or(|b| b.elapsed() >= pause)) {
            self.rows = self.collect(e, &key, app.set.view);
            self.lately = if self.cloud && key.page == Page::Shelf && self.at.0 == Id::ROOT && key.search.is_empty() { lately(e, 12) } else { vec![] };
            if !same_place {
                self.sel.clear();
                self.anchor = None;
            } else {
                let there: HashSet<Id> = self.rows.iter().map(|r| r.id).collect();
                self.sel.retain(|s| there.contains(s));
            }
            self.key = key;
            self.built = Some(Instant::now());
            self.turn += 1;
        } else if self.key.changes != changes {
            ctx.request_repaint_after(pause);
        }

        // Their originals may have been moved, or their disk unplugged.
        if !same_place || self.looked.is_none_or(|l| l.elapsed() > Duration::from_secs(8)) {
            self.looked = Some(Instant::now());
            let ids: Vec<Id> = self.rows.iter().chain(&self.lately).filter(|r| !r.dir).map(|r| r.id).take(3000).collect();
            let e = e.clone();
            app.rt.spawn_blocking(move || e.look_near(&ids));
        }

        // Counting takes a while; the folders are there before it's done.
        let known = self.sums.lock().clone();
        if self.weighed.as_ref().is_none_or(|w| !Arc::ptr_eq(w, &known)) {
            weigh(&mut self.rows, &known);
            // Folders sorted by size move.
            if self.sort.is_some_and(|s| s.0 == Col::Size) {
                self.key.changes = u64::MAX;
            }
            self.weighed = Some(known);
        }
        if self.sums_key != Some(changes) && !self.sums_busy.load(Relaxed) && self.sums_at.is_none_or(|a| a.elapsed() > Duration::from_millis(250)) {
            let first = self.sums_key.is_none();
            self.sums_key = Some(changes);
            self.sums_at = Some(Instant::now());
            if first {
                *self.sums.lock() = Arc::new(sums(e));
            } else {
                self.sums_busy.store(true, Relaxed);
                let (e, s, b, ctx) = (e.clone(), self.sums.clone(), self.sums_busy.clone(), ctx.clone());
                app.rt.spawn_blocking(move || {
                    let n = sums(&e);
                    *s.lock() = Arc::new(n);
                    b.store(false, Relaxed);
                    ctx.request_repaint();
                });
            }
        }
    }

    fn collect(&self, e: &Engine, k: &Key2, view: View) -> Vec<Row> {
        let sums = self.sums.lock().clone();
        let in_album = if matches!(k.part, Part::Album(_)) { e.albums() } else { vec![] };
        let mut rows: Vec<Row> = e.peek(|p| {
            let ix = p.index();
            if !k.search.is_empty() {
                let words: Vec<&str> = k.search.split_whitespace().collect();
                return ix
                    .all()
                    .filter(|i| i.trashed == 0 && {
                        let n = i.name.to_lowercase();
                        words.iter().all(|w| n.contains(w))
                    })
                    .filter(|i| !ix.in_trash(i.id) && !ix.chain(i.id).first().is_some_and(|t| hidden(t)))
                    .take(3000)
                    .map(|i| Row::new(p, i, true))
                    .collect();
            }
            match k.page {
                Page::Shelf => {
                    let at = self.at.0;
                    // At the top, the folders are on the left already.
                    ix.children(at).filter(|i| if k.cloud { !hidden(i) } else { !(at == Id::ROOT && i.is_dir()) }).map(|i| Row::new(p, i, false)).collect()
                }
                Page::Only(Pile::Photos | Pile::Video) if matches!(k.part, Part::Album(_)) => {
                    let Part::Album(id) = k.part else { return vec![] };
                    in_album.iter().find(|a| a.id == id).map_or(vec![], |a| a.files.iter().filter_map(|f| ix.get(*f)).filter(|i| i.trashed == 0 && !ix.in_trash(i.id)).map(|i| Row::new(p, i, true)).collect())
                }
                Page::Only(pile @ (Pile::Photos | Pile::Video)) if k.part == Part::Loved => ix.all().filter(|i| i.pinned && !i.is_dir() && i.trashed == 0 && pile.has(media::kind(&i.name)) && !ix.in_trash(i.id)).map(|i| Row::new(p, i, true)).collect(),
                Page::Only(pile) => ix.all().filter(|i| !i.is_dir() && i.trashed == 0 && pile.has(media::kind(&i.name)) && !ix.in_trash(i.id)).map(|i| Row::new(p, i, true)).collect(),
                Page::Recent => return newest(p, 1000),
                Page::Trash => ix.trash().map(|i| Row::new(p, i, true)).collect(),
                _ => vec![],
            }
        });
        weigh(&mut rows, &sums);
        let name = |a: &Row, b: &Row| natural(&a.name, &b.name);
        match self.sort {
            Some((c, down)) => rows.sort_by(|a, b| {
                let o = match c {
                    Col::Name => name(a, b),
                    Col::Size => a.size.cmp(&b.size),
                    Col::Added if k.page == Page::Trash => a.trashed.cmp(&b.trashed),
                    Col::Added => a.added.cmp(&b.added),
                    Col::Changed => a.modified.cmp(&b.modified),
                };
                b.dir.cmp(&a.dir).then(if down { o.reverse() } else { o }).then_with(|| name(a, b))
            }),
            None if k.page == Page::Recent => {}
            None if k.page == Page::Trash => rows.sort_by_key(|r| -r.trashed),
            None if !k.search.is_empty() => rows.sort_by(|a, b| b.dir.cmp(&a.dir).then_with(|| name(a, b))),
            // A chat reads downwards to the newest; the others start with it.
            None if k.page == Page::Shelf && view == View::Chat && !k.cloud => rows.sort_by(|a, b| b.dir.cmp(&a.dir).then_with(|| if a.dir { name(a, b) } else { a.added.cmp(&b.added).then_with(|| name(a, b)) })),
            None => rows.sort_by(|a, b| b.dir.cmp(&a.dir).then_with(|| if a.dir { name(a, b) } else { b.modified.cmp(&a.modified).then_with(|| name(a, b)) })),
        }
        rows
    }

    /// What's done with a menu on one row: to all chosen, if it's one of them.
    fn with(&self, id: Id) -> Vec<Id> {
        if self.sel.contains(&id) { self.sel.iter().copied().collect() } else { vec![id] }
    }
    fn chosen(&self) -> Vec<Id> {
        self.rows.iter().map(|r| r.id).filter(|i| self.sel.contains(i)).collect()
    }

    // ---- doing ----

    fn act(&mut self, app: &mut App, e: &Arc<Engine>, a: Act) {
        match a {
            Act::Go(id) => {
                self.at = Id2(id);
                self.page = Page::Shelf;
                self.search.clear();
                self.sel.clear();
            }
            Act::Find(id) => {
                if let Some(p) = e.look(|ix| ix.get(id).map(|i| i.parent)) {
                    self.act(app, e, Act::Go(p));
                    // The rows are gone through before anything's drawn.
                    self.refresh(app, e, &app.window.lock().clone().unwrap_or_default());
                    self.act(app, e, Act::Only(id));
                    self.scroll_to = Some(id);
                }
            }
            Act::Twins => {
                self.act(app, e, Act::Page(Page::Prefs));
                self.prefs.at = super::prefs::At::Twins;
            }
            Act::NoAlbum(id, name) => self.dialog = Some(Dialog::Sure(super::dialogs::Sure::NoAlbum(id, name))),
            Act::Love(..) | Act::ToAlbum(_) | Act::AddTo(..) | Act::TakeOut(..) | Act::NewAlbum(_) => self.act_album(app, e, a),
            Act::Page(p) => {
                self.part = Part::All;
                self.prefs.at = Default::default();
                self.page = p;
                self.search.clear();
                self.sel.clear();
            }
            Act::Only(id) => {
                self.picking = false;
                self.sel = [id].into();
                self.anchor = Some(id);
            }
            Act::Pick(id, range) => {
                self.picking = true;
                let at = |id: Id| self.rows.iter().position(|r| r.id == id);
                if range
                    && let (Some(a), Some(b)) = (self.anchor.and_then(at), at(id))
                {
                    self.sel.extend(self.rows[a.min(b)..=a.max(b)].iter().map(|r| r.id));
                } else {
                    if !self.sel.remove(&id) {
                        self.sel.insert(id);
                    }
                    self.anchor = Some(id);
                }
            }
            Act::PickAll(ids, on) => {
                self.picking = true;
                self.anchor = None;
                if on {
                    self.sel.extend(ids);
                } else {
                    self.sel.retain(|id| !ids.contains(id));
                }
            }
            Act::Open(id) => {
                let Some(i) = e.look(|ix| ix.get(id).cloned()) else { return };
                if i.trashed != 0 {
                    return;
                }
                // The arrow keys go on from here.
                self.sel.clear();
                self.anchor = Some(id);
                if i.is_dir() {
                    return self.act(app, e, Act::Go(id));
                }
                if matches!(media::kind(&i.name), Sort::Picture | Sort::Video) && !i.name.to_lowercase().ends_with(".svg") {
                    let mut ids: Vec<Id> = self.rows.iter().filter(|r| r.is_media()).map(|r| r.id).collect();
                    if !ids.contains(&id) {
                        ids = vec![id];
                    }
                    self.viewer = Some(Viewer::new(ids, id));
                    return;
                }
                if media::kind(&i.name) == Sort::Sound {
                    // Once more on the one that's playing: stop, or go on.
                    if let (Some(m), Some((now, _))) = (&app.music, self.tune)
                        && now == id
                    {
                        return m.turn();
                    }
                    return app.play_music(self.tracks(e, id), id);
                }
                app.open_file(id);
            }
            Act::Sync(id) => {
                let (e, post) = (e.clone(), app.post.clone());
                app.rt.spawn_blocking(move || post.send(super::Msg::SyncFrom(id, e.place_of(id))));
            }
            Act::Unsync(p) => {
                e.stop_backup(&p);
                self.moving_at = None;
                app.say(format!("{} isn't synced any more. What's on the shelf stays there.", p.file_name().unwrap_or_default().to_string_lossy()));
            }
            Act::SyncNow(p) => {
                e.sync_now(&p);
                if !e.is_ready() {
                    app.say("It starts as soon as the shelf is connected.");
                }
            }
            Act::Clip(ids) => app.copy_files(ids),
            Act::ClipPicture(id) => app.bring(id, super::coming::Then::Copy),
            Act::ClipName(id) => {
                let window = app.window.lock().clone();
                if let (Some(n), Some(c)) = (e.look(|ix| ix.get(id).map(|i| i.name.clone())), window) {
                    c.copy_text(n);
                    app.say("Name copied");
                }
            }
            Act::Paste => app.paste(self.folder()),
            Act::Wallpaper(id) => app.bring(id, super::coming::Then::Wallpaper),
            Act::Outside(id) => app.open_file(id),
            Act::Reveal(id) => {
                let Some(p) = self.outside(app, e, id).filter(|_| app.set.folder_on) else { return app.say("Turn on the folder in the settings to see it in your file manager.") };
                reveal(&p);
            }
            Act::Copy(ids) => {
                let post = app.post.clone();
                app.rt.spawn(async move {
                    if let Some(f) = rfd::AsyncFileDialog::new().set_title("Save copies to").pick_folder().await {
                        post.send(super::Msg::SaveTo(f.path().into(), ids));
                    }
                });
            }
            Act::Keep(ids, on) => {
                e.set_keep(&ids, on);
                app.say(if on { "Kept on this PC from now on" } else { "May leave this PC when space is needed" });
            }
            Act::Free(ids) => {
                e.free_space(&ids);
                app.say("Freed. It's still in the channel.");
            }
            Act::Rename(id) => {
                if let Some(n) = e.look(|ix| ix.get(id).map(|i| i.name.clone())) {
                    self.dialog = Some(Dialog::rename(id, n));
                }
            }
            Act::Look(id) => self.dialog = e.look(|ix| ix.get(id).map(Dialog::look)),
            Act::Pin(id, on) => e.set_pinned(id, on),
            Act::Move(ids) => self.dialog = Some(Dialog::move_to(ids)),
            Act::MoveTo(ids, to) => {
                e.move_to(&ids, to);
                let place = if to == Id::ROOT { self.top_name().to_string() } else { e.look(|ix| ix.get(to).map(|i| i.name.clone())).unwrap_or_default() };
                app.say(format!("Moved to {place}"));
                self.sel.clear();
            }
            Act::Trash(ids) => {
                let n = ids.len();
                e.trash(&ids);
                app.say(if n == 1 { "Moved to the trash".into() } else { format!("Moved {n} to the trash") });
                if let Some(t) = &mut app.toast {
                    t.undo = ids;
                    t.until = Instant::now() + Duration::from_secs(9);
                }
                self.sel.clear();
            }
            Act::Restore(ids) => {
                e.restore_items(&ids);
                app.say("Put back");
                self.sel.clear();
            }
            Act::Purge(ids) => self.dialog = Some(Dialog::purge(ids)),
            Act::Retry(id) => e.retry(id),
            Act::Pause(id, on) => e.pause_one(id, on),
            Act::DropGet(n) => e.drop_get(n),
            Act::Unkeep(id) => e.set_keep(&[id], false),
            Act::NewFolder => self.dialog = Some(Dialog::new_folder(self.folder())),
            Act::FromTelegram => self.dialog = Some(Dialog::from_telegram(self.folder())),
            Act::Seal(ids) => {
                e.seal(&ids);
                app.say("Encrypting. Each file is fetched, then sent again.");
            }
            Act::DontSeal(id) => e.dont_seal(id),
            Act::AddFiles | Act::AddFolder => {
                let (post, to, dir) = (app.post.clone(), self.folder(), matches!(a, Act::AddFolder));
                app.rt.spawn(async move {
                    let d = rfd::AsyncFileDialog::new().set_title("Add to the shelf");
                    let l = if dir { d.pick_folders().await } else { d.pick_files().await };
                    if let Some(l) = l {
                        post.send(super::Msg::Picked(to, l.into_iter().map(|f| f.path().into()).collect()));
                    }
                });
            }
        }
    }

    /// The tracks around one, in the order they're shown.
    fn tracks(&self, e: &Engine, id: Id) -> Vec<Id> {
        let l: Vec<Id> = self.rows.iter().filter(|r| !r.dir && r.kind == Sort::Sound).map(|r| r.id).collect();
        if l.contains(&id) {
            return l;
        }
        // From somewhere else, like those added lately: its folder then.
        e.look(|ix| {
            let Some(i) = ix.get(id) else { return vec![id] };
            let mut l: Vec<&Item> = ix.children(i.parent).filter(|i| !i.is_dir() && i.trashed == 0 && media::kind(&i.name) == Sort::Sound).collect();
            l.sort_by(|a, b| natural(&a.name, &b.name));
            l.into_iter().map(|i| i.id).collect()
        })
    }

    /// Under which name it's remembered how this place is sorted.
    fn sort_place(&self) -> Option<String> {
        if !self.search.trim().is_empty() {
            return Some("search".into());
        }
        match self.page {
            Page::Shelf => Some(self.at.0.hex()),
            Page::Only(p @ (Pile::Docs | Pile::Music)) => Some(p.name().into()),
            Page::Trash => Some("Trash".into()),
            _ => None,
        }
    }
    /// How this place is sorted if nothing else was chosen.
    fn usual(&self, app: &App) -> (Col, bool) {
        match self.page {
            _ if !self.search.trim().is_empty() => (Col::Name, false),
            Page::Shelf if app.set.view == View::Chat && !self.cloud => (Col::Added, false),
            Page::Trash => (Col::Added, true),
            _ => (Col::Changed, true),
        }
    }
    fn sort_by(&mut self, app: &mut App, s: Option<(Col, bool)>) {
        self.sort = s;
        let Some(p) = self.sort_place() else { return };
        match s {
            Some(s) => app.set.sorts.insert(p, s),
            None => app.set.sorts.remove(&p),
        };
        app.save();
    }
    /// The button that sorts, with its menu.
    fn sort_button(&mut self, app: &mut App, ui: &mut Ui, t: &Th, b: Rect) {
        let q = icon_button(ui, t, b, Ic::Sort, "Sort", if self.sort.is_some() { t.link } else { t.sub });
        let mut new = None;
        egui::Popup::menu(&q).show(|ui| new = self.sort_lines(app, ui, t, 156.0));
        if let Some(n) = new {
            self.sort_by(app, n);
        }
    }
    /// What it can be sorted by. The choice, if one was made.
    fn sort_lines(&self, app: &App, ui: &mut Ui, t: &Th, w: f32) -> Option<Option<(Col, bool)>> {
        let usual = self.usual(app);
        let now = self.sort.unwrap_or(usual);
        let mut new = None;
        {
            for (c, name) in [(Col::Name, "Name"), (Col::Changed, "Date changed"), (Col::Added, if self.page == Page::Trash { "Date deleted" } else { "Date added" }), (Col::Size, "Size")] {
                let on = now.0 == c;
                // The same again turns it round.
                if choice(ui, t, name, on, Some(if now.1 { Ic::Down } else { Ic::Up }), w) {
                    new = Some((c, if on { !now.1 } else { c != Col::Name }));
                    ui.close();
                }
            }
        }
        new.map(|n| Some(n).filter(|n| *n != usual))
    }

    /// With which folder here one on the shelf is synced, and whether it's
    /// only a part of that.
    fn sync_of(&self, e: &Engine, id: Id) -> Option<(std::path::PathBuf, bool)> {
        if self.synced.is_empty() {
            return None;
        }
        let up: Vec<Id> = e.look(|ix| ix.chain(id).iter().rev().map(|i| i.id).collect());
        up.iter().enumerate().find_map(|(n, id)| self.synced.iter().find(|s| s.0 == *id).map(|s| (s.1.clone(), n > 0)))
    }
    fn is_synced(&self, id: Id) -> bool {
        self.synced.iter().any(|s| s.0 == id)
    }

    /// Where a file is in the folder on this computer.
    fn outside(&self, app: &App, e: &Engine, id: Id) -> Option<std::path::PathBuf> {
        let m = app.shelf.as_ref()?.mount.as_ref()?;
        Some(m.at().join(e.look(|ix| ix.path(id))))
    }

    /// Keeps the trail of where one was.
    fn remember(&mut self) {
        let now = (self.page, self.part, self.at.0);
        if self.trail.get(self.trail_at) == Some(&now) {
            return;
        }
        if !self.trail.is_empty() {
            self.trail.truncate(self.trail_at + 1);
        }
        self.trail.push(now);
        if self.trail.len() > 100 {
            self.trail.remove(0);
        }
        self.trail_at = self.trail.len() - 1;
    }
    /// Back to where one was before, or on again.
    fn walk(&mut self, e: &Engine, on: bool) {
        let there = |t: &(Page, Part, Id)| t.0 != Page::Shelf || t.2 == Id::ROOT || e.look(|ix| ix.is_dir(t.2) && !ix.in_trash(t.2));
        let to = if on { (self.trail_at + 1..self.trail.len()).find(|n| there(&self.trail[*n])) } else { (0..self.trail_at.min(self.trail.len())).rev().find(|n| there(&self.trail[*n])) };
        // A search is left first.
        if !on && !self.search.is_empty() {
            return self.search.clear();
        }
        let Some(n) = to else { return };
        (self.page, self.part) = (self.trail[n].0, self.trail[n].1);
        self.at = Id2(self.trail[n].2);
        self.trail_at = n;
        self.search.clear();
        self.sel.clear();
    }

    /// Letters go to the file that begins with them.
    fn go_to_letters(&mut self, ctx: &egui::Context) {
        let new: String = ctx.input(|i| i.events.iter().filter_map(|e| if let egui::Event::Text(s) = e { Some(s.as_str()) } else { None }).collect());
        if new.is_empty() {
            return;
        }
        let old = self.typed.1.is_none_or(|t| t.elapsed() > Duration::from_millis(1000));
        if old {
            if new.trim().is_empty() {
                return;
            }
            self.typed.0.clear();
        }
        self.typed.0 += &new.to_lowercase();
        self.typed.1 = Some(Instant::now());
        let word = self.typed.0.clone();
        // The same letter again: the next one that begins with it.
        let first = word.chars().next().unwrap_or(' ');
        let again = word.chars().count() > 1 && word.chars().all(|c| c == first);
        let from = self.anchor.and_then(|a| self.rows.iter().position(|r| r.id == a)).map_or(0, |n| n + again as usize);
        let find = |w: &str| {
            let n = self.rows.len();
            (0..n).map(|i| (from + i) % n).find(|i| self.rows[*i].name.to_lowercase().starts_with(w)).map(|i| self.rows[i].id)
        };
        if let Some(id) = find(&word).or_else(|| if again { find(&first.to_string()) } else { None }) {
            self.acts.push(Act::Only(id));
            self.scroll_to = Some(id);
        }
    }

    fn keys(&mut self, app: &App, e: &Engine, ctx: &egui::Context) {
        use egui::Modifiers as M;
        let typing = ctx.egui_wants_keyboard_input();
        let (back, on) = ctx.input(|i| (i.pointer.button_pressed(egui::PointerButton::Extra1), i.pointer.button_pressed(egui::PointerButton::Extra2)));
        if back || on {
            return self.walk(e, on);
        }
        // egui tells of text and plain pictures that are pasted. For anything
        // else there's only the key that's let go.
        if ctx.input(|i| i.modifiers.command) {
            self.ctrl = Some(Instant::now());
        }
        let ctrl = self.ctrl.is_some_and(|t| t.elapsed() < Duration::from_millis(600));
        let (mut copy, mut paste) = (false, false);
        ctx.input(|i| {
            for e in &i.events {
                match e {
                    egui::Event::Copy => copy = true,
                    egui::Event::Paste(_) | egui::Event::PasteImage(_) => (paste, self.told_v) = (true, true),
                    egui::Event::Key { key: Key::V, pressed: true, .. } => self.told_v = true,
                    egui::Event::Key { key: Key::V, pressed: false, modifiers, .. } => {
                        paste |= (ctrl || modifiers.command) && !self.told_v;
                        self.told_v = false;
                    }
                    _ => {}
                }
            }
        });
        if egui::Popup::is_any_open(ctx) {
            return;
        }
        let hit = |m: M, k: Key| ctx.input_mut(|i| i.consume_key(m, k));
        if hit(M::CTRL, Key::F) {
            ctx.memory_mut(|m| m.request_focus(EId::unique("search")));
        }
        if hit(M::NONE, Key::Escape) {
            if !self.sel.is_empty() {
                self.sel.clear();
            } else if !self.search.is_empty() {
                self.search.clear();
            } else if self.page != Page::Shelf {
                self.page = Page::Shelf;
            }
            return;
        }
        if typing {
            return;
        }
        if paste && !matches!(self.page, Page::Trash | Page::Prefs | Page::Transfers) {
            self.acts.push(Act::Paste);
        }
        for (k, on) in [(Key::ArrowLeft, false), (Key::ArrowRight, true)] {
            if hit(M::ALT, k) {
                return self.walk(e, on);
            }
        }
        if self.page == Page::Prefs {
            return;
        }
        if hit(M::NONE, Key::Backspace) && self.search.is_empty() {
            if self.page != Page::Shelf {
                self.acts.push(Act::Page(Page::Shelf));
            } else if self.at.0 != Id::ROOT {
                self.acts.push(Act::Find(self.at.0));
            }
            return;
        }
        if let Some(m) = &app.music
            && self.typed.1.is_none_or(|t| t.elapsed() > Duration::from_millis(1000))
            && ctx.memory(|m| m.focused().is_none())
            && hit(M::NONE, Key::Space)
        {
            m.turn();
        }
        if hit(M::CTRL, Key::A) {
            self.sel = self.rows.iter().map(|r| r.id).collect();
            self.picking = true;
        }
        if hit(M::CTRL | M::SHIFT, Key::N) {
            self.acts.push(Act::NewFolder);
        }
        self.go_to_letters(ctx);
        let all = self.chosen();
        if copy && !all.is_empty() && self.page != Page::Trash {
            let one = if let [one] = all[..] { self.rows.iter().find(|r| r.id == one && r.is_picture()) } else { None };
            self.acts.push(one.map_or_else(|| Act::Clip(all.clone()), |r| Act::ClipPicture(r.id)));
        }
        if hit(M::NONE, Key::Delete) && !all.is_empty() {
            self.acts.push(if self.page == Page::Trash { Act::Purge(all.clone()) } else { Act::Trash(all.clone()) });
        }
        if let [one] = all[..] {
            if hit(M::NONE, Key::F2) {
                self.acts.push(Act::Rename(one));
            }
            if hit(M::NONE, Key::Enter) {
                self.acts.push(Act::Open(one));
            }
        }
        let ends = if hit(M::NONE, Key::Home) { self.rows.first() } else if hit(M::NONE, Key::End) { self.rows.last() } else { None };
        if let Some(id) = ends.map(|r| r.id) {
            self.acts.push(Act::Only(id));
            self.scroll_to = Some(id);
        }
        let step = if hit(M::NONE, Key::ArrowDown) || hit(M::NONE, Key::ArrowRight) {
            1
        } else if hit(M::NONE, Key::ArrowUp) || hit(M::NONE, Key::ArrowLeft) {
            -1
        } else {
            0
        };
        if step != 0 && !self.rows.is_empty() {
            let last = self.rows.len() as i64 - 1;
            let now = self.anchor.and_then(|a| self.rows.iter().position(|r| r.id == a));
            let to = now.map_or(if step > 0 { 0 } else { last }, |n| (n as i64 + step).clamp(0, last)) as usize;
            let id = self.rows[to].id;
            self.acts.push(Act::Only(id));
            self.scroll_to = Some(id);
        }
    }

    // ---- left ----

    fn rail(&mut self, app: &mut App, ui: &mut Ui, r: Rect) {
        let t = app.t;
        let b = Rect::from_min_size(r.min, vec2(r.width(), HEAD));
        let q = ui.interact(b, EId::unique("menu"), Sense::click()).on_hover_text("Menu");
        named(&q, "Menu");
        let h = ui.ctx().animate_bool_with_time(q.id, q.hovered() || q.has_focus(), 0.1);
        if q.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        icon(ui.painter(), Ic::Menu, b.center(), 23.0, mix(t.rail_ink, t.rail_on, h * 0.6));
        if q.clicked() {
            self.drawer = true;
        }
        let shelf = self.page == Page::Shelf || self.page == Page::Transfers;
        let at = |ui: &mut Ui, y: f32, name: &str, i: Ic, on: bool| {
            let b = Rect::from_min_size(pos2(r.left(), y), vec2(r.width(), 54.0));
            let q = ui.interact(b, EId::unique(("rail", name)), Sense::click());
            let h = ui.ctx().animate_bool_with_time(q.id, q.hovered() || q.has_focus(), 0.1);
            if q.hovered() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            }
            let ink = if on { t.rail_on } else { mix(t.rail_ink, t.rail_on, h * 0.35) };
            ui.painter().rect_filled(b, 0.0, if on { mix(t.rail, Color32::WHITE, 0.07) } else { mix(t.rail, Color32::WHITE, h * 0.035) });
            icon(ui.painter(), i, pos2(b.center().x, b.top() + 20.0), 22.0, ink);
            text(ui.painter(), pos2(b.center().x, b.top() + 41.0), Align2::CENTER_CENTER, name, 11.0, W::M, ink, r.width() - 6.0);
            named(&q, name);
            q.clicked()
        };
        let mut y = b.bottom();
        for (name, i, p) in [("Shelf", Ic::Chat, Page::Shelf), ("Videos", Ic::Film, Page::Only(Pile::Video)), ("Photos", Ic::Photo, Page::Only(Pile::Photos)), ("Docs", Ic::Doc, Page::Only(Pile::Docs)), ("Music", Ic::Music, Page::Only(Pile::Music)), ("Trash", Ic::Trash, Page::Trash)] {
            let on = if p == Page::Shelf { shelf } else { self.page == p };
            if at(ui, y, name, i, on) {
                self.acts.push(Act::Page(p));
            }
            y += 54.0;
        }
        if r.bottom() - 54.0 >= y && at(ui, r.bottom() - 54.0, "Settings", Ic::Gear, self.page == Page::Prefs) {
            self.acts.push(Act::Page(Page::Prefs));
        }
    }

    /// The menu that slides in from the left.
    fn drawer(&mut self, app: &mut App, e: &Arc<Engine>, ui: &mut Ui, full: Rect) {
        let t = app.t;
        let open = ui.ctx().animate_bool_with_time(EId::unique("drawer moves"), self.drawer, 0.14);
        if open == 0.0 {
            return;
        }
        egui::Area::new(EId::unique("drawer")).order(egui::Order::Foreground).fixed_pos(full.min).show(ui.ctx(), |ui| {
            ui.set_clip_rect(full);
            // It's as large as the window, or the wheel goes to what's behind.
            ui.expand_to_include_rect(full);
            let behind = ui.interact(full, EId::unique("drawer behind"), Sense::click());
            ui.painter().rect_filled(full, 0.0, Color32::from_black_alpha((95.0 * open) as u8));
            const WIDE: f32 = 272.0;
            let r = Rect::from_min_size(full.min - vec2(WIDE * (1.0 - open), 0.0), vec2(WIDE, full.height()));
            ui.interact(r, EId::unique("drawer itself"), Sense::click());
            ui.painter().rect_filled(r, 0.0, t.side);
            self.face.draw(app, e, ui, r.min + vec2(45.0, 43.0), 50.0);
            let title = if app.set.channel_title.is_empty() { "Teleshelf" } else { &app.set.channel_title };
            text(ui.painter(), r.min + vec2(20.0, 86.0), Align2::LEFT_CENTER, title, 14.0, W::M, t.ink, WIDE - 40.0);
            if !app.set.bot.is_empty() {
                text(ui.painter(), r.min + vec2(20.0, 105.0), Align2::LEFT_CENTER, &format!("@{}", app.set.bot), 12.5, W::N, t.sub, WIDE - 40.0);
            }
            let mut y = r.top() + 124.0;
            ui.painter().hline(r.x_range(), y, Stroke::new(1.0, t.line));
            y += 8.0;
            let mut picked = false;
            let tall = ((full.height() - 140.0) / 8.0).clamp(30.0, 40.0);
            let mut go = |ui: &mut Ui, i: Ic, name: &str| {
                let b = Rect::from_min_size(pos2(r.left(), y), vec2(WIDE, tall));
                y += tall;
                let q = ui.interact(b, EId::unique(("drawer", name)), Sense::click());
                named(&q, name);
                if q.hovered() || q.has_focus() {
                    ui.painter().rect_filled(b, 0.0, mix(t.side, t.ink, 0.06));
                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                }
                icon(ui.painter(), i, pos2(b.left() + 32.0, b.center().y), 21.0, t.sub);
                text(ui.painter(), pos2(b.left() + 62.0, b.center().y), Align2::LEFT_CENTER, name, 13.5, W::M, t.ink, WIDE - 74.0);
                picked |= q.clicked();
                q.clicked()
            };
            for (i, name, a) in [(Ic::Folder, "New folder", Act::NewFolder), (Ic::Clip, "Add files", Act::AddFiles), (Ic::Pack, "Add a folder", Act::AddFolder), (Ic::Plane, "From Telegram", Act::FromTelegram), (Ic::Up, "Transfers", Act::Page(Page::Transfers)), (Ic::Trash, "Trash", Act::Page(Page::Trash)), (Ic::Gear, "Settings", Act::Page(Page::Prefs))] {
                if go(ui, i, name) {
                    self.acts.push(a);
                }
            }
            if go(ui, Ic::Book, "Guide") {
                self.dialog = Some(Dialog::Guide { page: 1 });
            }
            // This one stays open, to see what it does.
            let b = Rect::from_min_size(pos2(r.left(), y), vec2(WIDE, tall));
            icon(ui.painter(), Ic::Moon, pos2(b.left() + 32.0, b.center().y), 21.0, t.sub);
            text(ui.painter(), pos2(b.left() + 62.0, b.center().y), Align2::LEFT_CENTER, "Night mode", 13.5, W::M, t.ink, 150.0);
            let q = ui.interact(b, EId::unique("night line"), Sense::click());
            if q.hovered() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            }
            let mut dark = t.dark;
            let turned = switch_at(ui, &t, pos2(b.right() - 20.0, b.center().y), "Night mode", &mut dark).changed();
            if turned || q.clicked() {
                app.set.light = t.dark;
                app.restyle();
                app.save();
            }
            if r.bottom() - 52.0 > b.bottom() {
                text(ui.painter(), pos2(r.left() + 20.0, r.bottom() - 34.0), Align2::LEFT_CENTER, "Teleshelf", 12.5, W::M, t.sub, 200.0);
                text(ui.painter(), pos2(r.left() + 20.0, r.bottom() - 17.0), Align2::LEFT_CENTER, concat!("Version ", env!("CARGO_PKG_VERSION")), 12.0, W::N, t.sub, 200.0);
            }
            if picked || behind.clicked() || self.drawer && ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape)) {
                self.drawer = false;
            }
        });
    }

    fn search_field(&mut self, ui: &mut Ui, t: &Th, f: Rect, hint: &str) {
        field(ui, t, f, EId::unique("search"), &mut self.search, Field { hint, round: 17.0, size: 13.0, left: 33.0, right: 34.0, quiet: true, ..Default::default() });
        icon(ui.painter(), Ic::Search, pos2(f.left() + 18.0, f.center().y), 15.0, t.sub);
        if !self.search.is_empty() && icon_button(ui, t, Rect::from_center_size(pos2(f.right() - 17.0, f.center().y), vec2(28.0, 28.0)), Ic::Close, "Clear the search", t.sub).clicked() {
            self.search.clear();
        }
    }

    fn side(&mut self, app: &mut App, e: &Arc<Engine>, ui: &mut Ui, r: Rect) {
        let t = app.t;
        // Search.
        let f = Rect::from_min_size(r.min + vec2(10.0, 10.0), vec2(r.width() - 20.0, 34.0));
        self.search_field(ui, &t, f, if r.width() > 260.0 { "Search files and folders" } else { "Search" });

        let foot = self.strip(app, e, ui, r);
        let foot = self.update_card(app, e, ui, r.with_max_y(foot));
        let list = Rect::from_min_max(pos2(r.left(), f.bottom() + 8.0), pos2(r.right(), foot));
        let sums = self.sums.lock().clone();
        let mut all: Vec<(Item, Sum)> = e.look(|ix| ix.children(Id::ROOT).filter(|i| i.is_dir() && !hidden(i)).cloned().collect::<Vec<_>>()).into_iter().map(|i| (sums.of.get(&i.id).cloned().unwrap_or_default(), i)).map(|(s, i)| (i, s)).collect();
        all.sort_by(|(a, x), (b, y)| b.pinned.cmp(&a.pinned).then_with(|| y.last.0.max(b.added).cmp(&x.last.0.max(a.added))));
        let top = e.look(|ix| ix.chain(self.at.0).first().map(|i| i.id));
        let here = self.page == Page::Shelf && self.search.is_empty();
        let n = all.len() + 1;
        let mut c = ui.new_child(egui::UiBuilder::new().max_rect(list));
        c.set_clip_rect(list.intersect(ui.clip_rect()));
        egui::ScrollArea::vertical().id_salt("folders").auto_shrink(false).show_rows(&mut c, LINE, n, |ui, range| {
            for k in range {
                let (rect, q) = ui.allocate_exact_size(vec2(r.width(), LINE), Sense::click());
                if k == 0 {
                    let s = sums.of.get(&Id::ROOT).cloned().unwrap_or_default();
                    self.chat_line(ui, &t, rect, &q, Id::ROOT, "Quick drop", (COLOURS[0], Ic::Drop), false, &s, 0, here && self.at.0 == Id::ROOT);
                } else {
                    let (i, s) = &all[k - 1];
                    self.chat_line(ui, &t, rect, &q, i.id, &i.name, show::folder(i), i.pinned, s, i.added, here && top == Some(i.id));
                    self.folder_menu(e, &q, &t, i, app.shows_folder());
                }
            }
        });
        if all.is_empty() {
            let y = list.top() + LINE + 14.0;
            para(ui.painter(), pos2(list.left() + 20.0, y), "Folders show up here, the one you used last on top. Drop a folder on this window, or make one with New folder.", 13.0, W::N, t.sub, list.width() - 40.0);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn chat_line(&mut self, ui: &mut Ui, t: &Th, r: Rect, q: &Response, id: Id, name: &str, look: (Color32, Ic), pinned: bool, s: &Sum, added: i64, on: bool) {
        let p = ui.painter();
        let target = self.dragging.is_some() && ui.rect_contains_pointer(r);
        if target {
            self.drop_on = Some(id);
        }
        let h = ui.ctx().animate_bool_with_time(q.id, q.hovered() || q.has_focus(), 0.08);
        let fill = if on { t.sel } else { mix(t.side, t.ink, h * 0.045) };
        p.rect_filled(r, 0.0, fill);
        if target {
            p.rect_stroke(r.shrink(2.0), 8.0, Stroke::new(2.0, t.accent), StrokeKind::Inside);
        }
        badge(p, pos2(r.left() + 33.0, r.center().y), 44.0, look.0, look.1);
        if self.is_synced(id) {
            sync_mark(p, pos2(r.left() + 33.0, r.center().y), 40.0, fill);
        }
        let (x, right) = (r.left() + 65.0, r.right() - 12.0);
        let (ink, dim) = if on { (Color32::WHITE, t.sel_ink) } else { (t.ink, t.sub) };
        let when = s.last.0.max(added);
        let mut edge = right;
        if when > 0 {
            edge = text(p, pos2(right, r.top() + 20.0), Align2::RIGHT_CENTER, &show::brief(when, now()), 12.0, W::N, dim, 90.0).left() - 6.0;
        }
        if pinned {
            icon(p, Ic::Pin, pos2(edge - 5.0, r.top() + 20.0), 13.0, dim);
            edge -= 16.0;
        }
        text(p, pos2(x, r.top() + 20.0), Align2::LEFT_CENTER, name, 13.5, W::M, ink, edge - x);
        let mut edge = right;
        let left = s.waiting + s.failed;
        if left > 0 {
            let label = if left > 999 { "999+".to_string() } else { left.to_string() };
            let g = line(p, &label, 11.0, W::M, Th::ON, 60.0);
            let b = Rect::from_min_max(pos2(right - (g.size().x + 13.0).max(19.0), r.top() + 31.0), pos2(right, r.top() + 50.0));
            p.rect_filled(b, 9.5, if s.failed > 0 { t.danger } else if on { t.sel_ink.gamma_multiply(0.35) } else { t.button });
            text(p, b.center(), Align2::CENTER_CENTER, &label, 11.0, W::M, if s.failed > 0 && t.dark { t.rail } else { Th::ON }, 60.0);
            edge = b.left() - 8.0;
        }
        let (line2, c) = if s.failed > 0 {
            (format!("{} couldn't go up", s.failed), if on { dim } else { t.warn })
        } else if s.files == 0 {
            (if id == Id::ROOT { "For files without a folder".into() } else { "Empty".to_string() }, dim)
        } else {
            (s.last.1.clone(), dim)
        };
        text(p, pos2(x, r.top() + 40.5), Align2::LEFT_CENTER, &line2, 13.0, W::N, c, edge - x);
        named(q, name);
        if q.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        if q.clicked() {
            self.acts.push(Act::Go(id));
        }
    }

    fn folder_menu(&mut self, e: &Engine, q: &Response, t: &Th, i: &Item, mounted: bool) {
        let mut a = None;
        q.context_menu(|ui| a = folder_items(e, ui, t, i, mounted, self.sync_of(e, i.id)));
        self.acts.extend(a);
    }

    /// The file to speak of while several are moving: the same one until it's
    /// through, and none for only a blink.
    fn current(&mut self) -> Option<Transfer> {
        let same = |a: &Transfer, b: &Transfer| a.id == b.id && a.kind == b.kind;
        if let Some((since, x)) = &mut self.current {
            match self.transfers.iter().find(|n| same(n, x)) {
                Some(n) if matches!(n.state, Going2::Now | Going2::Paused) => {
                    *x = n.clone();
                    return Some(x.clone());
                }
                // Through: seen to be full for a moment.
                None if since.elapsed() < Duration::from_millis(800) => {
                    x.done = x.size;
                    return Some(x.clone());
                }
                _ => {}
            }
        }
        let next = self.transfers.iter().find(|x| x.state == Going2::Now);
        // Nothing moves: the one that will go on.
        let next = next.or_else(|| self.transfers.iter().filter(|x| !matches!(x.state, Going2::Failed(_))).max_by_key(|x| x.done > 0)).cloned();
        self.current = next.clone().map(|x| (Instant::now(), x));
        next
    }

    /// What's under way, if anything is.
    fn doing(&self, app: &App, e: &Arc<Engine>) -> Option<Doing> {
        let st = e.remote.status().borrow().clone();
        let waited = (st.paused_until - now()).max(0) / 1000;
        let failed = self.transfers.iter().filter(|x| matches!(x.state, Going2::Failed(_))).count();
        let left = self.transfers.len() - failed;
        let ready = e.is_ready();
        let problem = st.trouble.as_ref().map(|x| x.to_string()).or_else(|| if ready { None } else { e.restore_state().and_then(|r| r.problem) });
        // With those that are done already.
        let (n, whole) = e.batch();
        let (done, all) = self.transfers.iter().filter(|x| !matches!(x.state, Going2::Failed(_))).fold((whole, whole), |a, x| (a.0 + x.done, a.1 + x.size));
        let any = |up: bool| self.transfers.iter().any(|x| x.state == Going2::Now && (x.kind == Way::Up) == up);
        let (up, down) = (any(true), any(false));
        let sealing = self.transfers.iter().all(|x| x.state != Going2::Now || x.kind == Way::Seal);
        let mut d = Doing { head: String::new(), share: None, bad: false, trouble: false, ready, moves: false, down: down && !up, left, failed, gone: n as usize, done, all };
        if let Some(p) = problem {
            (d.head, d.bad, d.trouble) = (p, true, true);
        } else if st.offline {
            (d.head, d.bad, d.trouble) = ("No connection. Trying again…".into(), true, true);
        } else if !ready {
            let r = e.restore_state().unwrap_or_default();
            d.head = if r.of > 0 { "Looking through the channel…".into() } else { "Connecting…".into() };
            d.share = (r.of > 0).then(|| r.looked as f32 / r.of as f32);
            d.trouble = true;
        } else if left > 0 {
            d.moves = !app.set.paused;
            d.head = match (up, down) {
                _ if app.set.paused => "Paused".into(),
                _ if waited > 3 => format!("Telegram asks to wait {waited} s"),
                (true, false) => "Uploading".into(),
                (false, true) if sealing => "Getting files to encrypt".into(),
                (false, true) => "Saving".into(),
                (true, true) => "Uploading and saving".into(),
                _ => "Waiting".into(),
            };
        } else if failed > 0 {
            (d.head, d.bad) = (format!("{} couldn't go up", show::count(failed, "file", "files")), true);
        } else {
            return None;
        }
        Some(d)
    }

    /// What's under way, at the bottom. Returns where it begins.
    fn strip(&mut self, app: &mut App, e: &Arc<Engine>, ui: &mut Ui, side: Rect) -> f32 {
        let t = app.t;
        let Some(d) = self.doing(app, e) else { return side.bottom() };
        // The other look has a ring for it, and needs the room.
        let full = d.left > 0 && side.height() > 440.0 && !self.cloud;
        let h = if full { 122.0 } else if d.share.is_some() || d.left > 0 { 48.0 } else { 36.0 };
        let r = Rect::from_min_max(pos2(side.left(), side.bottom() - h), side.max);
        let q = ui.interact(r, EId::unique("transfers"), Sense::click());
        let on = self.page == Page::Transfers;
        ui.painter().rect_filled(r, 0.0, if on || q.hovered() { mix(t.strip, t.accent, 0.10) } else if t.dark { mix(t.side, t.rail, 0.35) } else { t.soft });
        self.progress(app, e, ui, r, &d, full);
        named(&q, if self.cloud { "What's wrong" } else { "Transfers" });
        if q.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        let q = if d.bad { q.on_hover_text(&d.head) } else { q };
        if q.clicked() {
            self.acts.push(Act::Page(if on { Page::Shelf } else { Page::Transfers }));
        }
        r.top()
    }

    /// The words and the bars for it: one for the file at hand and one for everything, if there's room.
    fn progress(&mut self, app: &mut App, e: &Arc<Engine>, ui: &mut Ui, r: Rect, d: &Doing, full: bool) {
        let t = app.t;
        let speed = self.pace.map_or(0, |p| show::about(p.1));
        let &Doing { left, failed, moves, done, all, .. } = d;
        let (x0, x1) = (r.left() + 14.0, r.right() - 14.0);
        let y = r.top() + if r.height() > 40.0 { 17.0 } else { 18.0 };
        let mut end = x1;
        if left > 0 && d.ready {
            let (i, tip) = if app.set.paused { (Ic::Resume, "Go on") } else { (Ic::Pause, "Pause all") };
            if icon_button(ui, &t, Rect::from_center_size(pos2(x1 - 7.0, y), vec2(26.0, 26.0)), i, tip, t.sub).clicked() {
                app.set.paused = !app.set.paused;
                e.pause(app.set.paused);
                app.save();
            }
            end -= 24.0;
        }
        let p = ui.painter();
        if moves && speed > 1000 {
            end = text(p, pos2(end, y), Align2::RIGHT_CENTER, &format!("{}/s", show::size(speed)), 12.5, W::N, t.sub, 90.0).left() - 8.0;
        }
        let count = format!("{} of {}", show::number(d.gone), show::count(d.gone + left, "file", "files"));
        let words = if left > 0 && !full && moves { &count } else { &d.head };
        text(p, pos2(x0, y), Align2::LEFT_CENTER, words, 13.0, if full { W::M } else { W::N }, if d.bad { t.warn } else { t.ink }, end - x0);
        // Moves on smoothly, as the numbers come in steps.
        let line = |key: EId, y: f32, share: f32| {
            let share = ui.ctx().animate_value_with_time(key, share.clamp(0.0, 1.0), 0.4);
            bar(ui.painter(), Rect::from_min_max(pos2(x0, y), pos2(x1, y + 4.0)), share, &t);
        };
        let of = |a: u64, b: u64| if b > 0 { a as f32 / b as f32 } else { 0.0 };
        if full {
            let pair = |y: f32, a: &str, b: &str, small: bool| {
                let (size, ink) = if small { (11.5, t.sub) } else { (12.5, t.ink) };
                let l = text(p, pos2(x1, y), Align2::RIGHT_CENTER, b, 11.5, W::N, t.sub, (x1 - x0) * 0.6).left();
                text(p, pos2(x0, y), Align2::LEFT_CENTER, a, size, W::N, ink, l - x0 - 8.0);
            };
            if let Some(x) = self.current() {
                pair(r.top() + 39.0, &x.name, &show::percent(x.done, x.size), false);
                line(EId::unique(("one", x.id, x.size)), r.top() + 49.0, of(x.done, x.size));
                let part = if x.parts > 1 { format!(", part {} of {}", x.part, x.parts) } else { String::new() };
                // All that are still to come after this one.
                let more = left.saturating_sub(self.transfers.iter().any(|o| o.id == x.id && o.kind == x.kind) as usize);
                pair(r.top() + 63.0, &format!("{}{part}", show::part_of(x.done, x.size)), &if more > 0 { format!("and {} more", show::number(more)) } else { String::new() }, true);
            }
            let bad = if failed > 0 { format!(", {} failed", show::number(failed)) } else { String::new() };
            pair(r.top() + 84.0, &format!("{count}{bad}"), &show::percent(done, all), false);
            line(EId::unique("all of them"), r.top() + 94.0, of(done, all));
            let wait = if moves && speed > 10_000 { format!("{} left", show::wait((all - done) / speed)) } else { String::new() };
            pair(r.top() + 108.0, &show::part_of(done, all), &wait, true);
        } else if left > 0 {
            line(EId::unique("all of them"), r.top() + 32.0, of(done, all));
        } else if let Some(s) = d.share {
            line(EId::unique("looking"), r.top() + 32.0, s);
        }
    }

    // ---- middle ----

    fn view(&self, app: &App) -> View {
        match self.page {
            _ if !self.search.trim().is_empty() => View::List,
            Page::Only(Pile::Video | Pile::Photos) => View::Wall,
            // No pictures in here: show what there is.
            Page::Shelf if app.set.view == View::Wall && !self.rows.iter().any(|r| r.is_media()) => View::List,
            Page::Shelf => app.set.view,
            // Cards, that is.
            Page::Recent => View::Chat,
            _ => View::List,
        }
    }

    fn main(&mut self, app: &mut App, e: &Arc<Engine>, ui: &mut Ui, r: Rect) {
        let t = app.t;
        let head = Rect::from_min_size(r.min, vec2(r.width(), HEAD));
        ui.painter().rect_filled(head, 0.0, if t.dark { t.side } else { t.bg });
        ui.painter().hline(r.x_range(), head.bottom(), Stroke::new(1.0, if t.dark { t.rail } else { t.line }));
        if self.sel.is_empty() || self.page == Page::Transfers { self.header(app, e, ui, head) } else { self.chosen_header(app, e, ui, head) }
        let mut body = Rect::from_min_max(head.left_bottom() + vec2(0.0, 1.0), r.max);
        if self.page == Page::Transfers {
            return self.transfers(app, e, ui, body);
        }
        let shelf = self.page == Page::Shelf && self.search.trim().is_empty();
        if shelf && !self.cloud {
            let foot = Rect::from_min_max(pos2(r.left(), r.bottom() - 48.0), r.max);
            body.max.y = foot.top();
            self.footer(app, e, ui, foot);
        }
        let view = self.view(app);
        if shelf && view != View::List && !(self.cloud && view == View::Chat) {
            body.min.y += self.chips(e, ui, body, &t);
        }
        if self.is_media_page() {
            body.min.y += self.parts(ui, body, &t);
        }
        // Somewhere empty: let go of what's chosen.
        let back = ui.interact(body, EId::unique("behind"), Sense::click());
        if back.clicked() {
            self.sel.clear();
        }
        if shelf {
            let (mut a, mut sort) = (None, None);
            back.context_menu(|ui| {
                if item(ui, &t, Ic::Folder, "New folder") {
                    a = Some(Act::NewFolder);
                }
                if item(ui, &t, Ic::Clip, "Add files…") {
                    a = Some(Act::AddFiles);
                }
                if item(ui, &t, Ic::Pack, "Add a folder…") {
                    a = Some(Act::AddFolder);
                }
                if item(ui, &t, Ic::Plane, "From Telegram…") {
                    a = Some(Act::FromTelegram);
                }
                if item(ui, &t, Ic::Copy, "Paste") {
                    a = Some(Act::Paste);
                }
                if self.sort_for.is_some() {
                    gap(ui, &t);
                    let (r, _) = ui.allocate_exact_size(vec2(MENU, 22.0), Sense::hover());
                    text(ui.painter(), pos2(r.left() + 10.0, r.center().y), Align2::LEFT_CENTER, "Sort by", 12.0, W::N, t.sub, r.width());
                    if let Some(s) = self.sort_lines(app, ui, &t, MENU) {
                        sort = Some(s);
                    }
                }
            });
            self.acts.extend(a);
            if let Some(s) = sort {
                self.sort_by(app, s);
            }
        }
        let nothing = match view {
            View::List => self.rows.is_empty(),
            View::Chat if self.cloud => self.rows.is_empty(),
            _ => !self.rows.iter().any(|r| !r.dir),
        };
        if nothing {
            return self.nothing(e, ui, body, &t);
        }
        if view == View::Wall || view == View::Chat && self.cloud {
            self.zoom(app, ui, body);
        }
        match view {
            View::Chat if self.cloud => self.cards(app, e, ui, body),
            View::Chat => self.chat(app, e, ui, body),
            View::List => self.list(app, e, ui, body),
            View::Wall => self.wall(app, e, ui, body),
        }
    }

    /// Ctrl and the wheel make photos and cards larger or smaller.
    fn zoom(&mut self, app: &mut App, ui: &Ui, r: Rect) {
        let by = ui.input(|i| i.zoom_delta());
        if by != 1.0 && ui.is_enabled() && ui.rect_contains_pointer(r) {
            app.set.tile = (app.set.tile * by).clamp(0.6, 2.6);
            self.zoomed = Some(Instant::now());
            self.cells_for.2 = -1;
        }
        if let Some(z) = self.zoomed {
            let wait = Duration::from_millis(700);
            if z.elapsed() >= wait {
                self.zoomed = None;
                app.save();
            } else {
                ui.ctx().request_repaint_after(wait - z.elapsed());
            }
        }
    }

    fn nothing(&self, e: &Engine, ui: &mut Ui, r: Rect, t: &Th) {
        if self.search.trim().is_empty() && self.page != Page::Trash && !e.is_ready() && e.look(|ix| ix.all().next().is_none()) {
            return self.coming_back(e, ui, r, t);
        }
        let (i, a, b) = if !self.search.trim().is_empty() {
            (Ic::Search, "Nothing found", "No file or folder has that in its name.")
        } else {
            match self.page {
                Page::Trash => (Ic::Trash, "The trash is empty", "What you delete stays here for a while."),
                Page::Only(_) if self.part == Part::Loved => (Ic::Heart, "No favourites yet", "Right-click a photo or video, or use the heart when it's open."),
                Page::Only(_) if self.album().is_some() => (Ic::Photo, "Nothing in this album yet", "Choose photos or videos and click Add to album, or drop them on its name."),
                Page::Only(_) => (Ic::Search, "None yet", "Files of this kind show up here, wherever they are on the shelf."),
                _ if self.rows.is_empty() => (Ic::Up, "Nothing in here yet", "Drop files or folders anywhere on this window."),
                _ => (Ic::Folder, "Only folders in here", "Choose one above."),
            }
        };
        let c = r.center() - vec2(0.0, 24.0);
        let p = ui.painter();
        p.circle_filled(c - vec2(0.0, 30.0), 34.0, mix(t.chat, t.accent, 0.14));
        icon(p, i, c - vec2(0.0, 30.0), 30.0, t.link);
        text(p, c + vec2(0.0, 28.0), Align2::CENTER_CENTER, a, 16.0, W::M, t.ink, r.width() - 30.0);
        text(p, c + vec2(0.0, 50.0), Align2::CENTER_CENTER, b, 13.0, W::N, t.sub, r.width() - 30.0);
    }

    /// The shelf is being put back on an empty computer.
    fn coming_back(&self, e: &Engine, ui: &mut Ui, r: Rect, t: &Th) {
        let s = e.restore_state().unwrap_or_default();
        let share = if s.of > 0 { s.looked as f32 / s.of as f32 } else { 0.0 };
        let share = ui.ctx().animate_value_with_time(EId::unique("coming back"), share, 0.4);
        let c = pos2(r.center().x, r.center().y - 120.0);
        let p = ui.painter();
        p.circle_stroke(c, 58.0, Stroke::new(8.0, if t.dark { t.soft } else { t.line }));
        if s.of > 0 {
            ring(p, c, 58.0, 8.0, share.clamp(0.01, 1.0), t.accent);
            text(p, c, Align2::CENTER_CENTER, &format!("{:.0}%", share * 100.0), 25.0, W::B, t.ink, 100.0);
        } else {
            let a = ui.input(|i| i.time) as f32 * 2.5;
            p.add(egui::Shape::line((0..24).map(|i| c + egui::Vec2::angled(a + i as f32 * 0.07) * 58.0).collect(), Stroke::new(8.0, t.accent)));
            icon(p, Ic::Cloud, c, 40.0, t.link);
            ui.ctx().request_repaint_after(Duration::from_millis(33));
        }
        text(p, c + vec2(0.0, 92.0), Align2::CENTER_CENTER, "Opening your shelf", 18.0, W::B, t.ink, r.width());
        let steps = [
            (s.connected, if s.connected { "The bot is connected" } else { "Connecting the bot" }.to_string()),
            (s.list.is_some() || s.of > 0, s.list.map_or(if s.of > 0 { "No list there, so every message is looked at" } else { "Looking for the list of files" }.into(), |l| format!("The list of files from {}", show::full(l)))),
            (false, if s.of > 0 { format!("Looking through {}, {} so far", show::count(s.of as usize, "message", "messages"), show::count(s.files as usize, "file", "files")) } else { "Putting folders and files back".into() }),
        ];
        let x = c.x - 130.0;
        let now = steps.iter().position(|s| !s.0).unwrap_or(2);
        for (n, (done, words)) in steps.iter().enumerate() {
            let y = c.y + 128.0 + n as f32 * 28.0;
            let k = pos2(x, y);
            if *done {
                p.circle_filled(k, 9.0, t.button);
                check(p, k, 4.6, Th::ON);
            } else {
                p.circle_stroke(k, 8.0, Stroke::new(2.0, if n == now { t.accent } else { t.line }));
            }
            text(p, pos2(x + 20.0, y), Align2::LEFT_CENTER, words, 13.5, W::N, if n <= now { t.ink } else { t.sub }, 300.0);
        }
        if let Some(w) = &s.problem {
            let r = Rect::from_center_size(pos2(c.x, c.y + 240.0), vec2(r.width().min(440.0), 40.0));
            para(p, r.min, w, 13.0, W::N, t.warn, r.width());
        } else {
            text(p, pos2(c.x, c.y + 226.0), Align2::CENTER_CENTER, "Only names and sizes are fetched now. Files come when you open them.", 12.5, W::N, t.sub, r.width() - 20.0);
        }
    }

    fn header(&mut self, app: &mut App, e: &Arc<Engine>, ui: &mut Ui, r: Rect) {
        let t = app.t;
        let mut right = r.right() - 8.0;
        let mut place = |w: f32| {
            right -= w;
            Rect::from_min_size(pos2(right, r.center().y - 17.0), vec2(w, 34.0))
        };
        let searching = !self.search.trim().is_empty();
        let shelf = self.page == Page::Shelf && !searching;
        if shelf {
            let q = icon_button(ui, &t, place(34.0), Ic::Dots, "More", t.sub);
            let here = e.look(|ix| ix.get(self.at.0).cloned());
            let mounted = app.shows_folder();
            let mut a = None;
            egui::Popup::menu(&q).show(|ui| {
                for (i, name, x) in [(Ic::Folder, "New folder", Act::NewFolder), (Ic::Clip, "Add files…", Act::AddFiles), (Ic::Pack, "Add a folder…", Act::AddFolder), (Ic::Plane, "From Telegram…", Act::FromTelegram)] {
                    if item(ui, &t, i, name) {
                        a = Some(x);
                    }
                }
                if let Some(i) = &here {
                    gap(ui, &t);
                    a = folder_items(e, ui, &t, i, mounted, self.sync_of(e, i.id)).or(a.take());
                }
            });
            self.acts.extend(a);
        }
        if r.width() > 380.0 && self.page != Page::Transfers && ui.ctx().content_rect().width() >= 1000.0 && !searching {
            let b = place(36.0);
            if icon_button(ui, &t, b, Ic::Info, if app.set.about { "Hide details" } else { "Show details" }, if app.set.about { t.link } else { t.sub }).clicked() {
                app.set.about = !app.set.about;
            }
        }
        if shelf {
            let cards = if self.cloud { (View::Chat, Ic::Wall, "Cards") } else { (View::Chat, Ic::Chat, "As a chat") };
            for (v, i, tip) in [(View::Wall, if self.cloud { Ic::Photo } else { Ic::Wall }, "Pictures"), (View::List, Ic::List, "Compact list"), cards] {
                let b = place(36.0);
                let on = app.set.view == v;
                if on {
                    ui.painter().rect_filled(b.shrink(2.0), 8.0, mix(if t.dark { t.side } else { t.bg }, t.accent, 0.16));
                }
                if icon_button(ui, &t, b, i, tip, if on { t.link } else { t.sub }).clicked() {
                    app.set.view = v;
                    self.key = Key2::default();
                }
            }
        }
        if self.sort_for.is_some() && !(self.rows.is_empty() && self.sort.is_none()) {
            let b = place(36.0);
            self.sort_button(app, ui, &t, b);
        }
        if self.view(app) == View::Wall {
            self.wall_buttons(ui, &t, &mut place);
        }
        if self.page == Page::Trash && !self.rows.is_empty() {
            let b = place(wide(ui, "Empty the trash"));
            if button_at(ui, &t, b.shrink2(vec2(0.0, 1.0)), "Empty the trash", Kind::Danger, true).clicked() {
                self.acts.push(Act::Purge(self.rows.iter().map(|r| r.id).collect()));
            }
        }
        if self.page == Page::Transfers {
            let label = if app.set.paused { "Go on" } else { "Pause all" };
            let b = place(wide(ui, label));
            if button_at(ui, &t, b.shrink2(vec2(0.0, 1.0)), label, Kind::Soft, true).clicked() {
                app.set.paused = !app.set.paused;
                e.pause(app.set.paused);
                app.save();
            }
        }
        let mut x = r.left() + 16.0;
        let chain: Vec<(Id, String)> = if shelf { e.look(|ix| ix.chain(self.at.0).iter().map(|i| (i.id, i.name.clone())).collect()) } else { vec![] };
        if chain.len() > 1 {
            let b = Rect::from_min_size(pos2(r.left() + 6.0, r.center().y - 17.0), vec2(34.0, 34.0));
            if icon_button(ui, &t, b, Ic::Back, "Back", t.sub).clicked() {
                self.acts.push(Act::Go(chain[chain.len() - 2].0));
            }
            x += 28.0;
        }
        let max = right - x - 10.0;
        let y = r.top() + 19.0;
        // The path, each part to click on; the last one is where we are.
        if chain.len() > 1 {
            let mut at = x;
            for (n, (id, name)) in chain.iter().enumerate() {
                let last = n + 1 == chain.len();
                let room = x + max - at;
                if room < 20.0 {
                    break;
                }
                let w = if last { room } else { room.min(max / chain.len() as f32) };
                let g = line(ui.painter(), name, 15.0, W::M, t.ink, w);
                let b = Rect::from_min_size(pos2(at, y - g.size().y / 2.0), g.size());
                let mut c = if last { t.ink } else { t.sub };
                if !last {
                    let q = ui.interact(b, EId::unique(("path", *id)), Sense::click());
                    if q.hovered() {
                        c = t.link;
                        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                    }
                    if q.clicked() {
                        self.acts.push(Act::Go(*id));
                    }
                }
                text(ui.painter(), pos2(at, y), Align2::LEFT_CENTER, name, 15.0, W::M, c, w);
                at = b.right() + 7.0;
                if !last {
                    icon(ui.painter(), Ic::Next, pos2(at, y + 0.5), 11.0, t.sub);
                    at += 8.0;
                }
            }
        } else {
            let name = match self.page {
                _ if searching => format!("Search for “{}”", self.search.trim()),
                Page::Shelf => chain.first().map_or(self.top_name().into(), |c| c.1.clone()),
                Page::Only(p) => self.album().map_or(p.name().into(), |a| a.1.clone()),
                Page::Recent => "Recent".into(),
                Page::Trash => "Trash".into(),
                Page::Transfers => "Transfers".into(),
                Page::Prefs => String::new(),
            };
            text(ui.painter(), pos2(x, y), Align2::LEFT_CENTER, &name, 15.0, W::M, t.ink, max);
        }
        let sub = match self.page {
            Page::Shelf if shelf => {
                let s = if self.cloud && self.at.0 == Id::ROOT { self.total() } else { self.sums.lock().of.get(&self.at.0).cloned().unwrap_or_default() };
                let s = if s.files == 0 { "No files".into() } else { format!("{}, {}", show::count(s.files, "file", "files"), show::size(s.size)) };
                match self.sync_of(e, self.at.0) {
                    Some((p, false)) => {
                        // The end of the path says the most.
                        let nice = super::nice(&p);
                        let l: Vec<&str> = nice.split('/').filter(|x| !x.is_empty()).collect();
                        format!("{s}, synced with {}", if l.len() > 3 { format!("…/{}", l[l.len() - 2..].join("/")) } else { nice.clone() })
                    }
                    Some((p, true)) => format!("{s}, synced as part of {}", p.file_name().unwrap_or_default().to_string_lossy()),
                    None => s,
                }
            }
            Page::Trash if !searching => match app.set.limits.trash_days {
                0 => "Stays here until you empty it".into(),
                n => format!("Deleted for good after {n} days"),
            },
            Page::Transfers => {
                let left: u64 = self.transfers.iter().filter(|x| !matches!(x.state, Going2::Failed(_))).map(|x| x.size.saturating_sub(x.done)).sum();
                let speed = self.pace.map_or(0, |p| show::about(p.1));
                match (left, speed) {
                    (0, _) => "Nothing left to do".into(),
                    (l, s) if s > 10_000 && !app.set.paused => format!("{} left, {}", show::size(l), show::wait(l / s)),
                    (l, _) => format!("{} left", show::size(l)),
                }
            }
            _ => {
                let n = self.rows.len();
                let s: u64 = self.rows.iter().map(|r| r.size).sum();
                if n == 0 { "Nothing here".into() } else { format!("{}, {}", show::count(n, if searching { "result" } else { "file" }, if searching { "results" } else { "files" }), show::size(s)) }
            }
        };
        text(ui.painter(), pos2(x, r.top() + 37.5), Align2::LEFT_CENTER, &sub, 12.0, W::N, t.sub, max);
    }

    fn chosen_header(&mut self, app: &mut App, _e: &Arc<Engine>, ui: &mut Ui, r: Rect) {
        let t = app.t;
        let ids = self.chosen();
        let size: u64 = self.rows.iter().filter(|r| self.sel.contains(&r.id)).map(|r| r.size).sum();
        let mut right = r.right() - 8.0;
        let b = Rect::from_min_size(pos2(right - 34.0, r.center().y - 17.0), vec2(34.0, 34.0));
        if icon_button(ui, &t, b, Ic::Close, "Choose nothing", t.sub).clicked() {
            self.sel.clear();
        }
        right -= 38.0;
        let trash = self.page == Page::Trash;
        let mut all: Vec<(&str, Ic, Act)> = if trash { vec![("Delete for good", Ic::Trash, Act::Purge(ids.clone())), ("Put back", Ic::Undo, Act::Restore(ids.clone()))] } else { vec![("Delete", Ic::Trash, Act::Trash(ids.clone())), ("Move", Ic::Move, Act::Move(ids.clone())), ("Save a copy", Ic::Down, Act::Copy(ids.clone()))] };
        if let ([one], false) = (&ids[..], trash) {
            all.push(("Open", Ic::Eye, Act::Open(*one)));
        }
        if self.is_media_page() && !ids.is_empty() {
            all.push(match self.album() {
                Some(a) => ("Take out", Ic::Close, Act::TakeOut(ids.clone(), a.0)),
                None => ("Add to album", Ic::Photo, Act::ToAlbum(ids.clone())),
            });
            let on = !self.rows.iter().filter(|r| self.sel.contains(&r.id)).all(|r| r.loved);
            all.push((if on { "Favourite" } else { "No favourite" }, Ic::Heart, Act::Love(ids.clone(), on)));
        }
        let narrow = r.width() < if self.is_media_page() { 800.0 } else { 560.0 };
        for (label, i, a) in all {
            let c = if label.starts_with("Delete") { t.danger } else { t.link };
            let w = if narrow { 36.0 } else { line(ui.painter(), label, 13.0, W::M, c, 200.0).size().x + 44.0 };
            right -= w;
            let b = Rect::from_min_size(pos2(right, r.center().y - 17.0), vec2(w, 34.0));
            let q = ui.interact(b, EId::unique(("do", label)), Sense::click());
            let h = ui.ctx().animate_bool_with_time(q.id, q.hovered() || q.has_focus(), 0.1);
            ui.painter().rect_filled(b, 8.0, c.gamma_multiply(h * 0.12));
            icon(ui.painter(), i, pos2(b.left() + 18.0, b.center().y), 18.0, c);
            if !narrow {
                text(ui.painter(), pos2(b.left() + 32.0, b.center().y), Align2::LEFT_CENTER, label, 13.0, W::M, c, 200.0);
            }
            named(&q, label);
            if q.hovered() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            }
            if q.clicked() {
                self.acts.push(a);
            }
            right -= 2.0;
        }
        text(ui.painter(), pos2(r.left() + 16.0, r.center().y), Align2::LEFT_CENTER, &format!("{} chosen, {}", ids.len(), show::size(size)), 15.0, W::M, t.ink, right - r.left() - 24.0);
    }

    fn footer(&mut self, app: &mut App, e: &Engine, ui: &mut Ui, r: Rect) {
        let t = app.t;
        ui.painter().rect_filled(r, 0.0, if t.dark { t.side } else { t.bg });
        ui.painter().hline(r.x_range(), r.top(), Stroke::new(1.0, if t.dark { t.rail } else { t.line }));
        let b = Rect::from_min_size(pos2(r.left() + 6.0, r.center().y - 18.0), vec2(38.0, 36.0));
        let q = icon_button(ui, &t, b, Ic::Clip, "Add files", t.sub);
        let mut a = None;
        egui::Popup::menu(&q).show(|ui| {
            if item(ui, &t, Ic::Doc, "Files…") {
                a = Some(Act::AddFiles);
            }
            if item(ui, &t, Ic::Folder, "A folder…") {
                a = Some(Act::AddFolder);
            }
            if item(ui, &t, Ic::Plane, "From Telegram…") {
                a = Some(Act::FromTelegram);
            }
        });
        let w = wide(ui, "New folder");
        let n = Rect::from_min_size(pos2(r.right() - w - 6.0, r.center().y - 16.0), vec2(w, 32.0));
        if button_at(ui, &t, n, "New folder", Kind::Link, true).clicked() {
            a = Some(Act::NewFolder);
        }
        self.acts.extend(a);
        let name = if self.at.0 == Id::ROOT { None } else { e.look(|ix| ix.get(self.at.0).map(|i| i.name.clone())) };
        let s = name.map_or("Drop files here to add them".into(), |n| format!("Drop files here to add them to {n}"));
        text(ui.painter(), pos2(b.right() + 6.0, r.center().y), Align2::LEFT_CENTER, &s, 13.5, W::N, t.sub, n.left() - b.right() - 18.0);
    }

    /// The folders inside this one, in the bar under the header. Returns how
    /// high it is.
    fn chips(&mut self, e: &Engine, ui: &mut Ui, body: Rect, t: &Th) -> f32 {
        let dirs: Vec<Row> = self.rows.iter().filter(|r| r.dir).cloned().collect();
        if dirs.is_empty() {
            return 0.0;
        }
        // Laid out first, for the height.
        let mut at: Vec<Rect> = vec![];
        let (mut x, mut y) = (12.0, 8.0);
        for d in &dirs {
            let w = line(ui.painter(), &d.name, 13.0, W::M, t.ink, 170.0).size().x + if d.parts > 0 { line(ui.painter(), &d.parts.to_string(), 12.0, W::N, t.sub, 60.0).size().x + 6.0 } else { 0.0 } + 44.0;
            if x + w > body.width() - 12.0 && x > 12.0 {
                x = 12.0;
                y += 36.0;
            }
            at.push(Rect::from_min_size(pos2(x, y), vec2(w, 30.0)));
            x += w + 6.0;
        }
        let whole = y + 38.0;
        let h = whole.min(116.0);
        let r = Rect::from_min_size(body.min, vec2(body.width(), h));
        ui.painter().rect_filled(r, 0.0, t.strip);
        ui.painter().hline(r.x_range(), r.bottom(), Stroke::new(1.0, if t.dark { t.rail } else { t.line }));
        let mut c = ui.new_child(egui::UiBuilder::new().max_rect(r));
        c.set_clip_rect(r.intersect(ui.clip_rect()));
        egui::ScrollArea::vertical().id_salt(("chips", self.at.0)).auto_shrink(false).show_viewport(&mut c, |ui, _| {
            ui.set_height(whole);
            let o = ui.min_rect().min;
            for (d, b) in dirs.iter().zip(&at) {
                let b = b.translate(o.to_vec2());
                if !b.intersects(ui.clip_rect()) {
                    continue;
                }
                let q = ui.interact(b, EId::unique(("chip", d.id)), Sense::click_and_drag());
                let h = ui.ctx().animate_bool_with_time(q.id, q.hovered() || q.has_focus(), 0.1);
                let on = self.sel.contains(&d.id);
                let target = self.dragging.as_ref().is_some_and(|l| !l.contains(&d.id)) && ui.rect_contains_pointer(b);
                if target {
                    self.drop_on = Some(d.id);
                }
                let p = ui.painter();
                p.rect_filled(b, 15.0, if on { t.pick() } else { mix(t.soft, t.ink, h * 0.06) });
                if target {
                    p.rect_stroke(b, 15.0, Stroke::new(2.0, t.accent), StrokeKind::Inside);
                }
                if !self.picking {
                    badge(p, pos2(b.left() + 16.0, b.center().y), 22.0, d.look.0, d.look.1);
                }
                let n = text(p, pos2(b.left() + 32.0, b.center().y), Align2::LEFT_CENTER, &d.name, 13.0, W::M, t.ink, 170.0);
                if d.parts > 0 {
                    text(p, pos2(n.right() + 6.0, b.center().y + 0.5), Align2::LEFT_CENTER, &d.parts.to_string(), 12.0, W::N, t.sub, 60.0);
                }
                self.row_events(e, ui, &q, t, d, Marks::default());
                if self.picking {
                    self.pick_box(ui, t, pos2(b.left() + 16.0, b.center().y), d.id, &d.name, false);
                }
            }
        });
        h + 1.0
    }

    // ---- chat ----

    fn lay_chat(&mut self, w: f32) {
        self.cells.clear();
        let mut y = 12.0;
        let mut push = |cells: &mut Vec<Cell>, h: f32, gap: f32, what: What| {
            // A new day begins with some room.
            if matches!(what, What::Day(_)) && !cells.is_empty() {
                y += 6.0;
            }
            cells.push(Cell { y, h, what });
            y += h + gap;
        };
        let n = now();
        let files: Vec<usize> = (0..self.rows.len()).filter(|i| !self.rows[*i].dir).collect();
        // Days only make sense one after the other.
        let by_day = self.sort.is_none_or(|s| s.0 == Col::Added);
        let mut last = None;
        let mut k = 0;
        while k < files.len() {
            let r = &self.rows[files[k]];
            let d = show::local(r.added).date();
            if last != Some(d) && by_day {
                last = Some(d);
                push(&mut self.cells, 24.0, 8.0, What::Day(show::day(r.added, n)));
            }
            let pic = |r: &Row| r.is_media() && r.facts.width > 0;
            if !pic(r) {
                push(&mut self.cells, 58.0, 4.0, What::File(files[k]));
                k += 1;
                continue;
            }
            let mut end = k + 1;
            while end < files.len() && end - k < 9 {
                let q = &self.rows[files[end]];
                if !pic(q) || q.added - self.rows[files[end - 1]].added > 600_000 || show::local(q.added).date() != d {
                    break;
                }
                end += 1;
            }
            let most = MEDIA.min(w);
            if end - k == 1 {
                let a = r.facts.width as f32 / r.facts.height.max(1) as f32;
                let size = if a >= 1.0 { vec2(most, (most / a).clamp(120.0, 260.0)) } else { vec2((280.0 * a).clamp(190.0, 260.0), 280.0) };
                push(&mut self.cells, size.y, 4.0, What::One(files[k], size));
            } else {
                let l = album_lines(end - k);
                let tile = ((most - 3.0 * (l[0] - 1) as f32) / l[0] as f32 * if l[0] == 2 { 0.72 } else { 0.86 }).round();
                push(&mut self.cells, l.len() as f32 * (tile + 3.0) - 3.0, 4.0, What::Album(files[k..end].to_vec()));
            }
            k = end;
        }
    }

    fn chat(&mut self, app: &mut App, e: &Arc<Engine>, ui: &mut Ui, r: Rect) {
        let t = app.t;
        let pad = if r.width() > 520.0 { 18.0 } else { 10.0 };
        let w = (r.width() - 2.0 * pad).min(BUBBLE);
        let key = (self.turn, View::Chat, w as i32);
        if self.cells_for != key {
            self.lay_chat(w);
            self.cells_for = key;
        }
        let total = self.cells.last().map_or(0.0, |c| c.y + c.h + 12.0);
        // The newest is at the bottom, like in any chat.
        let push = (r.height() - total).max(0.0);
        let mut c = ui.new_child(egui::UiBuilder::new().max_rect(r));
        c.set_clip_rect(r.intersect(ui.clip_rect()));
        let cells = std::mem::take(&mut self.cells);
        let rows = std::mem::take(&mut self.rows);
        let mut area = egui::ScrollArea::vertical().id_salt(("chat", self.at.0, format!("{:?}", self.sort))).auto_shrink(false).stick_to_bottom(self.sort.is_none());
        if std::mem::take(&mut self.to_newest) {
            area = area.vertical_scroll_offset(total + push - r.height());
        }
        let out = area.show_viewport(&mut c, |ui, vp| {
            ui.set_height(total + push);
            let o = ui.min_rect().min + vec2(pad, push);
            if let Some(id) = self.scroll_to.take()
                && let Some(c) = cells.iter().find(|c| c.what.has(&rows, id))
            {
                ui.scroll_to_rect(Rect::from_min_size(o + vec2(0.0, c.y), vec2(10.0, c.h)), None);
            }
            let first = cells.partition_point(|c| c.y + c.h + push < vp.top());
            let seen: Vec<usize> = (first..cells.len()).take_while(|n| cells[*n].y + push < vp.bottom()).collect();
            let ids: Vec<Id> = seen.iter().flat_map(|n| cells[*n].what.ids(&rows)).collect();
            let marks: HashMap<Id, Marks> = ids.iter().copied().zip(e.marks(&ids)).collect();
            let right = r.right() - pad;
            for n in seen {
                let c = &cells[n];
                let y = o.y + c.y;
                let at = |w: f32| Rect::from_min_max(pos2(right - w, y), pos2(right, y + c.h));
                let last = matches!(cells.get(n + 1), None | Some(Cell { what: What::Day(_), .. }));
                match &c.what {
                    What::Day(s) => {
                        let g = line(ui.painter(), s, 12.5, W::M, t.ink, 300.0);
                        let b = Rect::from_center_size(pos2(r.center().x, y + 12.0), vec2(g.size().x + 20.0, 24.0));
                        ui.painter().rect_filled(b, 12.0, if t.dark { t.sel.gamma_multiply(0.55) } else { mix(t.accent, t.sub, 0.7).gamma_multiply(0.75) });
                        text(ui.painter(), b.center(), Align2::CENTER_CENTER, s, 12.5, W::M, Color32::WHITE, 300.0);
                    }
                    What::File(i) => {
                        let row = &rows[*i];
                        let page = if row.is_page() { self.pics.get(e, &app.rt, ui.ctx(), row.id, row.sid) } else { None };
                        self.file_bubble(e, ui, &t, at(w), row, marks[&row.id], last, page)
                    }
                    What::One(i, size) => self.media_bubble(app, e, ui, &t, at(size.x), &rows[*i], marks[&rows[*i].id]),
                    What::Album(l) => self.album_bubble(app, e, ui, &t, at(MEDIA.min(w)), l, &rows, &marks),
                    _ => {}
                }
            }
        });
        // The way back down to the newest.
        let end = total + push - r.height();
        let far = ui.ctx().animate_bool_with_time(EId::unique("far up"), self.sort.is_none() && out.state.clamped_offset().y < end - 160.0, 0.15);
        if far > 0.0 {
            let at = pos2(r.right() - 34.0, r.bottom() - 34.0 + 60.0 * (1.0 - far));
            let p = ui.painter().with_clip_rect(r);
            let q = ui.interact(Rect::from_center_size(at, vec2(42.0, 42.0)), EId::unique("to the newest"), Sense::click());
            named(&q, "To the newest");
            p.circle_filled(at + vec2(0.0, 1.0), 21.5, Color32::from_black_alpha(40));
            p.circle_filled(at, 21.0, if q.hovered() { mix(t.soft, t.ink, 0.08) } else if t.dark { t.soft } else { t.bg });
            icon(&p, Ic::Chevron, at + vec2(0.0, 0.5), 20.0, t.sub);
            if q.hovered() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            }
            if q.clicked() {
                self.to_newest = true;
                ui.ctx().request_repaint();
            }
        }
        self.cells = cells;
        self.rows = rows;
    }

    /// What stands under a file's name, and whether it's good news.
    fn told(&self, r: &Row, m: Marks) -> (String, u8) {
        if let (Some(x), false) = (self.moving.get(&r.id), m.up) {
            return match &x.state {
                Going2::Now if x.done == 0 && x.parts <= 1 => (format!("{}, uploading", show::size(x.size)), 1),
                Going2::Now if x.size == 0 || x.done == x.size => ("Finishing…".into(), 1),
                Going2::Now => (format!("{}{}", show::part_of(x.done, x.size), if x.parts > 1 { format!(", part {} of {}", x.part, x.parts) } else { String::new() }), 1),
                Going2::Waiting => (format!("{}, waiting", show::size(x.size)), 0),
                Going2::Paused => (format!("{}, paused", show::size(x.size)), 0),
                Going2::Failed(f) => (f.clone(), 2),
            };
        }
        let mut s = show::size(r.size);
        if r.parts > 1 {
            s += &format!(" in {} parts", r.parts);
        }
        if r.facts.length > 0 {
            s += &format!(", {}", show::length(r.facts.length / 1000));
        }
        (s, 0)
    }

    fn row_drag(&mut self, q: &Response, id: Id) {
        if q.drag_started() && self.page != Page::Trash {
            self.dragging = Some(self.with(id));
        }
    }

    /// A click opens. While choosing it chooses, as it does in the trash,
    /// where nothing can be opened.
    fn row_click(&mut self, ui: &Ui, q: &Response, id: Id) {
        if !q.clicked() {
            return;
        }
        let m = ui.input(|i| i.modifiers);
        if self.picking || m.command || m.shift || self.page == Page::Trash {
            self.acts.push(Act::Pick(id, m.shift));
        } else if !q.double_clicked() {
            // The second click of two would open whatever is there by then.
            self.acts.push(Act::Open(id));
        }
    }

    fn row_events(&mut self, e: &Engine, ui: &Ui, q: &Response, t: &Th, r: &Row, m: Marks) {
        named(q, &r.name);
        self.row_click(ui, q, r.id);
        self.row_drag(q, r.id);
        self.menu(e, q, t, r, m);
    }

    /// Whether the box to choose something with is there: under the pointer,
    /// and everywhere while choosing.
    fn boxed(&self, ui: &Ui, area: Rect) -> bool {
        self.picking || self.dragging.is_none() && over(ui, area)
    }

    /// The box itself. After what it's on, so that it gets its clicks.
    fn pick_box(&mut self, ui: &Ui, t: &Th, c: egui::Pos2, id: Id, name: &str, on_picture: bool) {
        // Not a stop for the Tab key: the keyboard has its own ways.
        let q = ui.interact(Rect::from_center_size(c, vec2(30.0, 30.0)), EId::unique(("pick", id)), Sense::CLICK);
        named(&q, &format!("Choose {name}"));
        let on = self.sel.contains(&id);
        let b = Rect::from_center_size(c, vec2(18.0, 18.0));
        let p = ui.painter();
        if on {
            p.rect_filled(b, 5.0, t.button);
            check(p, c, 8.0, Th::ON);
        } else {
            let (fill, edge) = if on_picture { (Color32::from_black_alpha(110), Color32::WHITE) } else { (t.field, t.sub) };
            p.rect(b, 5.0, fill, Stroke::new(1.6, if q.hovered() { t.accent } else { edge }), StrokeKind::Inside);
        }
        if q.clicked() {
            self.acts.push(Act::Pick(id, ui.input(|i| i.modifiers.shift)));
        }
    }

    /// The box before a month, for everything in it at once.
    fn month_box(&mut self, ui: &Ui, t: &Th, area: Rect, month: &str, rows: &[Row]) {
        let q = ui.interact(area, EId::unique(("pick month", month)), Sense::CLICK);
        named(&q, &format!("Choose all of {month}"));
        if q.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        let ids = || rows.iter().filter(|r| r.is_media()).map(|r| r.id);
        let (all, some) = (ids().all(|i| self.sel.contains(&i)), ids().any(|i| self.sel.contains(&i)));
        let c = pos2(area.left() + 17.0, area.top() + 15.0);
        let b = Rect::from_center_size(c, vec2(18.0, 18.0));
        let p = ui.painter();
        if some {
            p.rect_filled(b, 5.0, t.button);
            if all {
                check(p, c, 8.0, Th::ON);
            } else {
                p.hline(c.x - 4.5..=c.x + 4.5, c.y, Stroke::new(2.0, Th::ON));
            }
        } else {
            p.rect(b, 5.0, t.field, Stroke::new(1.6, if q.hovered() { t.accent } else { t.sub }), StrokeKind::Inside);
        }
        if q.clicked() {
            self.acts.push(Act::PickAll(ids().collect(), !all));
        }
    }

    fn menu(&mut self, e: &Engine, q: &Response, t: &Th, r: &Row, m: Marks) {
        let mut a = None;
        let synced = if r.dir { self.sync_of(e, r.id) } else { None };
        let ids = self.with(r.id);
        let (one, trash) = (ids.len() == 1, self.page == Page::Trash);
        let elsewhere = !matches!(self.page, Page::Shelf) || !self.search.trim().is_empty();
        let moving = self.moving.get(&r.id).map(|x| x.state.clone());
        let album = self.album().map(|a| a.0);
        q.context_menu(|ui| {
            if trash {
                if item(ui, t, Ic::Undo, "Put back") {
                    a = Some(Act::Restore(ids.clone()));
                }
                if item_c(ui, t, Ic::Trash, "Delete for good", t.danger) {
                    a = Some(Act::Purge(ids.clone()));
                }
                return;
            }
            if one && item(ui, t, if r.dir { Ic::Folder } else { Ic::Eye }, "Open") {
                a = Some(Act::Open(r.id));
            }
            if one && item(ui, t, Ic::Home, "Show in file manager") {
                a = Some(Act::Reveal(r.id));
            }
            if one && r.is_picture() {
                if item(ui, t, Ic::Copy, "Copy picture") {
                    a = Some(Act::ClipPicture(r.id));
                }
                if item(ui, t, Ic::Screen, "Set as wallpaper") {
                    a = Some(Act::Wallpaper(r.id));
                }
            } else if item(ui, t, Ic::Copy, "Copy") {
                a = Some(Act::Clip(ids.clone()));
            }
            if one && r.kind == Sort::Sound && !r.dir && item(ui, t, Ic::Eye, "Open in another program") {
                a = Some(Act::Outside(r.id));
            }
            if one && r.dir {
                match synced {
                    None => {
                        if item(ui, t, Ic::Sync, "Sync from this PC…") {
                            a = Some(Act::Sync(r.id));
                        }
                    }
                    Some((p, false)) => {
                        if item(ui, t, Ic::Sync, "Sync now") {
                            a = Some(Act::SyncNow(p.clone()));
                        }
                        if item(ui, t, Ic::Close, "Stop syncing") {
                            a = Some(Act::Unsync(p));
                        }
                    }
                    Some((_, true)) => {}
                }
            }
            if one && elsewhere && item(ui, t, Ic::Chat, "Go to its folder") {
                a = Some(Act::Find(r.id));
            }
            if one {
                match &moving {
                    Some(Going2::Failed(_)) => {
                        if item(ui, t, Ic::Retry, "Try again") {
                            a = Some(Act::Retry(r.id));
                        }
                    }
                    Some(s) => {
                        let p = *s == Going2::Paused;
                        if item(ui, t, if p { Ic::Resume } else { Ic::Pause }, if p { "Go on uploading" } else { "Pause this upload" }) {
                            a = Some(Act::Pause(r.id, !p));
                        }
                    }
                    None => {}
                }
                gap(ui, t);
            }
            if r.is_media() {
                if item(ui, t, Ic::Heart, if r.loved { "Remove from favourites" } else { "Add to favourites" }) {
                    a = Some(Act::Love(ids.clone(), !r.loved));
                }
                if item(ui, t, Ic::Photo, "Add to album…") {
                    a = Some(Act::ToAlbum(ids.clone()));
                }
                if let Some(x) = album
                    && item(ui, t, Ic::Close, "Take out of this album")
                {
                    a = Some(Act::TakeOut(ids.clone(), x));
                }
                gap(ui, t);
            }
            if item(ui, t, Ic::Down, "Save a copy…") {
                a = Some(Act::Copy(ids.clone()));
            }
            if one && m.keep {
                if item(ui, t, Ic::Screen, "No longer keep on this PC") {
                    a = Some(Act::Keep(ids.clone(), false));
                }
            } else if item(ui, t, Ic::Screen, "Keep on this PC") {
                a = Some(Act::Keep(ids.clone(), true));
            }
            if (!one || r.dir || (m.here && !m.original && m.up)) && item(ui, t, Ic::Cloud, "Free up space here") {
                a = Some(Act::Free(ids.clone()));
            }
            if e.can_seal(&ids) && item(ui, t, Ic::Lock, "Encrypt") {
                a = Some(Act::Seal(ids.clone()));
            }
            gap(ui, t);
            if one && item(ui, t, Ic::Pen, "Rename") {
                a = Some(Act::Rename(r.id));
            }
            if one && item(ui, t, Ic::Doc, "Copy name") {
                a = Some(Act::ClipName(r.id));
            }
            if one && r.dir && item(ui, t, Ic::Star, "Colour and picture") {
                a = Some(Act::Look(r.id));
            }
            if item(ui, t, Ic::Move, "Move to…") {
                a = Some(Act::Move(ids.clone()));
            }
            if item_c(ui, t, Ic::Trash, "Delete", t.danger) {
                a = Some(Act::Trash(ids.clone()));
            }
        });
        self.acts.extend(a);
    }

    /// The time and the ticks, in the corner. Returns where they begin.
    fn stamp(&self, p: &Painter, right: egui::Pos2, t: &Th, when: &str, m: Marks) -> f32 {
        let c = if m.failed { t.warn } else { t.sub };
        ticks(p, right, m.up, if m.up { t.link } else { c });
        let mut x = right.x - 22.0;
        if m.open {
            icon(p, Ic::Unlock, pos2(x - 5.0, right.y), 13.0, t.sub);
            x -= 16.0;
        }
        x = text(p, pos2(x, right.y), Align2::RIGHT_CENTER, when, 12.0, W::N, t.sub, 90.0).left() - 6.0;
        if m.up {
            let (i, c, _) = whereabouts(m, t);
            icon(p, i, pos2(x - 6.0, right.y), 14.0, c);
            x -= 18.0;
        }
        x
    }

    fn bubble_fill(&self, ui: &Ui, t: &Th, q: &Response, on: bool) -> Color32 {
        let h = ui.ctx().animate_bool_with_time(q.id, q.hovered() || q.has_focus(), 0.08);
        if on { t.mark } else { mix(t.bubble, t.ink, h * 0.035) }
    }

    #[allow(clippy::too_many_arguments)]
    fn file_bubble(&mut self, e: &Engine, ui: &mut Ui, t: &Th, most: Rect, row: &Row, m: Marks, tail: bool, page: Option<egui::TextureHandle>) {
        let t = &t.on_bubble();
        let (s, how) = self.told(row, m);
        let when = show::local(row.added).clock();
        // As wide as what's in it.
        let p = ui.painter();
        let wide = |s: &str, size: f32, w: W| line(p, s, size, w, t.ink, most.width()).size().x;
        let under = wide(&s, 12.5, W::N) + wide(&when, 12.0, W::N) + 28.0 + 14.0 + if m.up { 18.0 } else { 0.0 } + if m.open { 16.0 } else { 0.0 };
        let need = 63.0 + wide(&row.name, 13.5, W::M).max(under) + 13.0;
        let r = Rect::from_min_max(pos2(most.right() - need.clamp(220.0_f32.min(most.width()), most.width()), most.top()), most.max);
        let q = ui.interact(r, EId::unique(("row", row.id)), Sense::click_and_drag());
        let on = self.sel.contains(&row.id);
        let fill = self.bubble_fill(ui, t, &q, on);
        bubble(ui.painter(), r, fill, tail);
        let c = pos2(r.left() + 32.0, r.center().y);
        match page.filter(|_| !self.moving.contains_key(&row.id)) {
            Some(x) => sheet(ui.painter(), &x, Rect::from_center_size(c, vec2(42.0, 42.0)), 6.0.into(), t.dark),
            None => self.file_disc(ui, t, c, 42.0, row),
        }
        let p = ui.painter();
        let x = r.left() + 63.0;
        let edge = self.stamp(p, pos2(r.right() - 11.0, r.bottom() - 14.0), t, &when, m);
        let boxed = self.boxed(ui, r);
        text(p, pos2(x, r.top() + 20.0), Align2::LEFT_CENTER, &row.name, 13.5, W::M, t.ink, r.right() - if boxed { 34.0 } else { 12.0 } - x);
        text(p, pos2(x, r.top() + 39.0), Align2::LEFT_CENTER, &s, 12.5, W::N, [t.sub, t.link, t.warn][how as usize], edge - x - 4.0);
        self.row_events(e, ui, &q, t, row, m);
        if boxed {
            self.pick_box(ui, t, pos2(r.right() - 18.0, r.top() + 18.0), row.id, &row.name, false);
        }
        if how == 2 {
            q.on_hover_text(s);
        }
    }

    /// The round picture of a file: its kind, or how far it is.
    fn file_disc(&self, ui: &Ui, t: &Th, c: egui::Pos2, size: f32, row: &Row) {
        let p = ui.painter();
        if row.dir {
            badge(p, c, size, row.look.0, row.look.1);
            if self.is_synced(row.id) {
                sync_mark(p, c, size, t.bg);
            }
            return;
        }
        if let Some((_, going)) = self.tune.filter(|x| x.0 == row.id) {
            p.circle_filled(c, size / 2.0, t.button);
            return super::music::dancing(ui, c, size * 0.42, going, Th::ON);
        }
        match self.moving.get(&row.id) {
            Some(x) if x.state == Going2::Now => {
                disc(p, c, size, t.button, Ic::Up);
                let share = if x.size > 0 { x.done as f32 / x.size as f32 } else { 0.0 };
                let share = ui.ctx().animate_value_with_time(EId::unique(("ring", row.id)), share, 0.4);
                p.circle_stroke(c, size / 2.0 - 3.0, Stroke::new(2.0, Color32::from_white_alpha(50)));
                ring(p, c, size / 2.0 - 3.0, 2.2, share.clamp(0.01, 1.0), Th::ON);
            }
            Some(x) if matches!(x.state, Going2::Failed(_)) => disc(p, c, size, COLOURS[4], Ic::Warn),
            Some(_) => disc(p, c, size, mix(row.look.0, t.bubble, 0.45), row.look.1),
            None => disc(p, c, size, row.look.0, row.look.1),
        }
    }

    /// A picture in a frame, or what stands for it until it's there.
    #[allow(clippy::too_many_arguments)]
    fn tile(&mut self, app: &App, e: &Arc<Engine>, ui: &Ui, t: &Th, r: Rect, row: &Row, round: CornerRadius, big: bool) {
        // Next to the box, if that's there.
        let left = if self.boxed(ui, r) { 32.0 } else { 6.0 };
        let p = ui.painter();
        match self.pics.get(e, &app.rt, ui.ctx(), row.id, row.sid) {
            Some(x) if row.is_page() => {
                p.rect_filled(r, round, t.soft);
                let w = (r.width() * 0.8).min(r.height() * 1.25);
                sheet(p, &x, Rect::from_min_max(pos2(r.center().x - w / 2.0, r.top() + 9.0), pos2(r.center().x + w / 2.0, r.bottom())), CornerRadius { nw: 4, ne: 4, sw: 0, se: 0 }, t.dark);
            }
            Some(x) => picture(p, &x, r, round),
            None if row.is_page() => {
                p.rect_filled(r, round, t.soft);
                return self.file_disc(ui, t, r.center(), 50.0, row);
            }
            None => {
                p.rect_filled(r, round, mix(t.bubble, row.look.0, 0.28));
                icon(p, row.look.1, r.center(), 24.0, mix(row.look.0, Color32::WHITE, 0.35));
            }
        }
        if row.kind == Sort::Video {
            if big {
                p.circle_filled(r.center(), 22.0, Color32::from_black_alpha(140));
                play(p, r.center(), 8.5, Color32::WHITE);
            }
            if row.facts.length > 0 {
                let s = show::length(row.facts.length / 1000);
                let g = line(p, &s, 11.5, W::M, Color32::WHITE, 90.0);
                let b = Rect::from_min_size(r.min + vec2(left, 6.0), vec2(g.size().x + 12.0, 18.0));
                p.rect_filled(b, 9.0, Color32::from_black_alpha(150));
                text(p, b.center(), Align2::CENTER_CENTER, &s, 11.5, W::M, Color32::WHITE, 90.0);
            }
        }
        // How far one got, like a mark in a book.
        if let Some((at, length)) = if row.kind == Sort::Video { e.look(|ix| ix.spot(row.id)) } else { None } {
            let b = Rect::from_min_max(pos2(r.left(), r.bottom() - 4.0), r.max);
            p.rect_filled(b, 0.0, Color32::from_black_alpha(140));
            p.rect_filled(b.with_max_x(b.left() + b.width() * (at / length).clamp(0.0, 1.0) as f32), 0.0, t.accent);
        }
        if row.loved {
            let c = pos2(r.right() - 15.0, r.bottom() - 15.0);
            p.circle_filled(c, 10.0, Color32::from_black_alpha(130));
            heart(p, c, 11.0, true, Color32::from_rgb(0xff, 0x6b, 0x7d));
        }
        if let Some(x) = self.moving.get(&row.id)
            && x.state == Going2::Now
        {
            let c = pos2(r.right() - 17.0, r.top() + 17.0);
            p.circle_filled(c, 11.0, Color32::from_black_alpha(150));
            ring(p, c, 7.5, 2.0, if x.size > 0 { (x.done as f32 / x.size as f32).max(0.02) } else { 0.02 }, Color32::WHITE);
        }
    }

    /// The time on a picture, and whether it's safe.
    fn pill(&self, p: &Painter, r: Rect, when: &str, m: Marks) {
        let mark = m.up;
        let g = line(p, when, 11.5, W::N, Color32::WHITE, 90.0).size().x;
        let b = Rect::from_min_max(r.max - vec2(g + 32.0 + if mark { 17.0 } else { 0.0 } + if m.open { 15.0 } else { 0.0 }, 25.0), r.max - vec2(6.0, 6.0));
        p.rect_filled(b, 9.5, Color32::from_black_alpha(120));
        ticks(p, pos2(b.right() - 5.0, b.center().y), m.up, if m.failed { DARK.warn } else { Color32::WHITE });
        let x = text(p, pos2(b.right() - 24.0, b.center().y), Align2::RIGHT_CENTER, when, 11.5, W::N, Color32::WHITE, 90.0).left();
        if m.open {
            icon(p, Ic::Unlock, pos2(b.left() + 11.0, b.center().y), 12.5, Color32::WHITE);
        }
        if mark {
            icon(p, whereabouts(m, &DARK).0, pos2(x - 9.0, b.center().y), 13.0, if m.here { whereabouts(m, &DARK).1 } else { Color32::WHITE });
        }
    }

    /// Why a picture isn't in the channel, along its bottom.
    fn trouble(&self, p: &Painter, r: Rect, s: &str) {
        let b = Rect::from_min_max(pos2(r.left() + 6.0, r.bottom() - 50.0), pos2(r.right() - 6.0, r.bottom() - 29.0));
        p.rect_filled(b, 9.5, Color32::from_black_alpha(170));
        text(p, b.center(), Align2::CENTER_CENTER, s, 11.5, W::M, DARK.warn, b.width() - 14.0);
    }

    #[allow(clippy::too_many_arguments)]
    fn media_bubble(&mut self, app: &App, e: &Arc<Engine>, ui: &mut Ui, t: &Th, r: Rect, row: &Row, m: Marks) {
        let q = ui.interact(r, EId::unique(("row", row.id)), Sense::click_and_drag());
        self.tile(app, e, ui, t, r, row, 12.0.into(), true);
        if self.sel.contains(&row.id) {
            chosen(ui.painter(), r, t);
        } else if over(ui, r) {
            ui.painter().rect_filled(r, 12.0, Color32::from_white_alpha(10));
        }
        self.pill(ui.painter(), r, &show::local(row.added).clock(), m);
        let (s, how) = self.told(&Row { facts: Facts::default(), ..row.clone() }, m);
        if how == 2 {
            self.trouble(ui.painter(), r, &s);
        }
        self.row_events(e, ui, &q, t, row, m);
        if self.boxed(ui, r) {
            self.pick_box(ui, t, r.min + vec2(17.0, 17.0), row.id, &row.name, true);
        }
        q.on_hover_text(format!("{}\n{s}", row.name));
    }

    #[allow(clippy::too_many_arguments)]
    fn album_bubble(&mut self, app: &App, e: &Arc<Engine>, ui: &mut Ui, t: &Th, r: Rect, l: &[usize], rows: &[Row], marks: &HashMap<Id, Marks>) {
        let lines = album_lines(l.len());
        let h = (r.height() + 3.0) / lines.len() as f32;
        let places: Vec<(usize, usize, usize)> = lines.iter().enumerate().flat_map(|(y, k)| (0..*k).map(move |x| (y, x, *k))).collect();
        for (n, i) in l.iter().enumerate() {
            let row = &rows[*i];
            let (y, x, k) = places[n];
            let w = (r.width() + 3.0) / k as f32;
            let b = Rect::from_min_size(r.min + vec2(x as f32 * w, y as f32 * h), vec2(w - 3.0, h - 3.0));
            let (first, last) = (y == 0, y + 1 == lines.len());
            let at = |a: bool, b: bool| if a && b { 12 } else { 0 };
            let round = CornerRadius { nw: at(first, x == 0), ne: at(first, x + 1 == k), sw: at(last, x == 0), se: at(last, x + 1 == k) };
            let q = ui.interact(b, EId::unique(("row", row.id)), Sense::click_and_drag());
            self.tile(app, e, ui, t, b, row, round, false);
            if self.sel.contains(&row.id) {
                chosen(ui.painter(), b, t);
            } else if over(ui, b) {
                ui.painter().rect_filled(b, round, Color32::from_white_alpha(14));
            }
            let m = marks[&row.id];
            self.row_events(e, ui, &q, t, row, m);
            if self.boxed(ui, b) {
                self.pick_box(ui, t, b.min + vec2(17.0, 17.0), row.id, &row.name, true);
            }
            let (s, how) = self.told(row, m);
            if how == 2 {
                icon(ui.painter(), Ic::Warn, b.center(), 26.0, DARK.warn);
            }
            q.on_hover_text(format!("{}\n{s}", row.name));
        }
        let all: Vec<Marks> = l.iter().map(|i| marks[&rows[*i].id]).collect();
        let m = Marks { up: all.iter().all(|m| m.up), here: all.iter().all(|m| m.here), original: all.iter().all(|m| m.original), keep: all.iter().all(|m| m.keep), failed: all.iter().any(|m| m.failed), paused: false, open: all.iter().any(|m| m.open) };
        self.pill(ui.painter(), r, &show::local(rows[l[l.len() - 1]].added).clock(), m);
    }

    // ---- list ----

    fn list(&mut self, app: &mut App, e: &Arc<Engine>, ui: &mut Ui, r: Rect) {
        let t = app.t;
        ui.painter().rect_filled(r, 0.0, app.ground(t.bg));
        let trash = self.page == Page::Trash;
        let wide = r.width() > 560.0;
        // A narrow one leaves the room to the names.
        let dates = r.width() > 420.0;
        // Where the columns end.
        let where_w = if wide { 150.0 } else { 48.0 };
        let (x_where, x_date) = (r.right() - 12.0 - where_w, r.right() - 12.0 - where_w - if dates { 100.0 } else { 0.0 });
        let x_size = x_date - 16.0;
        let head = Rect::from_min_size(r.min, vec2(r.width(), 28.0));
        ui.painter().hline(r.x_range(), head.bottom(), Stroke::new(1.0, t.line));
        // The date that it's sorted by is the one that's shown.
        let changed = !trash && self.sort.is_some_and(|s| s.0 == Col::Changed);
        let when = if changed { Col::Changed } else { Col::Added };
        for (c, name, b, al) in [(Col::Name, "Name", Rect::from_x_y_ranges(r.left() + 14.0..=x_size - 90.0, head.y_range()), Align2::LEFT_CENTER), (Col::Size, "Size", Rect::from_x_y_ranges(x_size - 80.0..=x_size, head.y_range()), Align2::RIGHT_CENTER), (when, if trash { "Deleted" } else if changed { "Changed" } else { "Added" }, Rect::from_x_y_ranges(x_date..=x_where - 6.0, head.y_range()), Align2::LEFT_CENTER)] {
            if c == when && !dates {
                continue;
            }
            let q = ui.interact(b, EId::unique(("col", name)), Sense::click());
            let on = self.sort.filter(|s| s.0 == c);
            let ink = if on.is_some() || q.hovered() { t.ink } else { t.sub };
            let g = text(ui.painter(), al.pos_in_rect(&b), al, name, 12.0, if on.is_some() { W::M } else { W::N }, ink, 200.0);
            if let Some((_, down)) = on {
                let x = if al == Align2::RIGHT_CENTER { g.left() - 9.0 } else { g.right() + 9.0 };
                icon(ui.painter(), if down { Ic::Down } else { Ic::Up }, pos2(x, g.center().y), 11.0, ink);
            }
            if q.clicked() {
                let new = match self.sort {
                    Some((k, d)) if k == c && d == (c != Col::Name) => Some((c, !d)),
                    Some((k, _)) if k == c => None,
                    _ => Some((c, c != Col::Name)),
                };
                self.sort_by(app, new);
            }
        }
        if wide {
            text(ui.painter(), pos2(x_where, head.center().y), Align2::LEFT_CENTER, "Where", 12.0, W::N, t.sub, 100.0);
        }
        let area = Rect::from_min_max(head.left_bottom() + vec2(0.0, 1.0), r.max);
        let mut c = ui.new_child(egui::UiBuilder::new().max_rect(area));
        c.set_clip_rect(area.intersect(ui.clip_rect()));
        let rows = std::mem::take(&mut self.rows);
        let h = if rows.iter().any(|r| !r.place.is_empty()) { 42.0 } else { 34.0 };
        let mut scroll = egui::ScrollArea::vertical().id_salt(("list", self.at.0, format!("{:?}", self.page))).auto_shrink(false);
        if let Some(n) = self.scroll_to.take().and_then(|id| rows.iter().position(|r| r.id == id)) {
            scroll = scroll.vertical_scroll_offset((n as f32 * h - area.height() / 2.0).max(0.0));
        }
        let n = now();
        scroll.show_rows(&mut c, h, rows.len(), |ui, range| {
            let ids: Vec<Id> = rows[range.clone()].iter().map(|r| r.id).collect();
            let marks = e.marks(&ids);
            for (k, m) in range.zip(marks) {
                let row = &rows[k];
                let (b, q) = ui.allocate_exact_size(vec2(r.width(), h), Sense::click_and_drag());
                let on = self.sel.contains(&row.id);
                let glow = ui.ctx().animate_bool_with_time(q.id, over(ui, b) || q.has_focus(), 0.08);
                let p = ui.painter();
                p.rect_filled(b, 0.0, if on { t.pick() } else { mix(t.bg, t.ink, glow * 0.04) });
                p.hline(b.x_range(), b.bottom() - 0.5, Stroke::new(1.0, mix(t.bg, t.line, 0.55)));
                if row.dir && self.dragging.as_ref().is_some_and(|l| !l.contains(&row.id)) && ui.rect_contains_pointer(b) {
                    self.drop_on = Some(row.id);
                    p.rect_stroke(b.shrink(1.0), 6.0, Stroke::new(2.0, t.accent), StrokeKind::Inside);
                }
                let boxed = self.boxed(ui, b);
                if !boxed {
                    self.file_disc(ui, &t, pos2(b.left() + 27.0, b.center().y), 24.0, row);
                }
                let p = ui.painter();
                let x = b.left() + 48.0;
                let max = x_size - 84.0 - x - if m.open { 18.0 } else { 0.0 };
                let mid = b.center().y;
                if h > 40.0 {
                    let place = if row.place.is_empty() { self.top_name() } else { &row.place };
                    let g = text(p, pos2(x, mid - 8.0), Align2::LEFT_CENTER, &row.name, 13.0, W::M, t.ink, max);
                    text(p, pos2(x, mid + 9.0), Align2::LEFT_CENTER, place, 11.5, W::N, t.sub, max);
                    if m.open {
                        unlocked(ui, &t, pos2(g.right() + 11.0, mid - 8.0), &q);
                    }
                } else {
                    let g = text(p, pos2(x, mid), Align2::LEFT_CENTER, &row.name, 13.0, W::M, t.ink, max);
                    let extra = if row.dir { show::count(row.parts as usize, "file", "files") } else if row.facts.length > 0 { show::length(row.facts.length / 1000) } else { String::new() };
                    let mut to = g.right() + 8.0;
                    if m.open {
                        unlocked(ui, &t, pos2(to + 3.0, mid), &q);
                        to += 18.0;
                    }
                    if to + 52.0 < x + max {
                        text(ui.painter(), pos2(to, mid + 0.5), Align2::LEFT_CENTER, &extra, 12.0, W::N, t.sub, x + max - to);
                    }
                }
                let p = ui.painter();
                text(p, pos2(x_size, mid), Align2::RIGHT_CENTER, &if row.dir && row.parts == 0 { String::new() } else { show::size(row.size) }, 13.0, W::N, t.ink, 84.0);
                if dates {
                    text(p, pos2(x_date, mid), Align2::LEFT_CENTER, &show::brief(if trash { row.trashed } else if changed { row.modified } else { row.added }, n), 13.0, W::N, t.sub, 94.0);
                }
                let moving = self.moving.get(&row.id);
                if row.dir {
                } else if let (Some(x), true) = (moving.filter(|x| x.state == Going2::Now), wide) {
                    let share = if x.size > 0 { x.done as f32 / x.size as f32 } else { 0.0 };
                    bar(p, Rect::from_min_size(pos2(x_where, mid - 2.0), vec2(96.0, 4.0)), share, &t);
                    text(p, pos2(x_where + 106.0, mid), Align2::LEFT_CENTER, &format!("{:.0}%", share * 100.0), 12.0, W::N, t.link, 44.0);
                } else {
                    ticks(p, pos2(x_where + 16.0, mid), m.up, if m.up { t.link } else if m.failed { t.warn } else { t.sub });
                    if wide {
                        let (s, c) = match (m, moving.map(|x| &x.state)) {
                            (_, Some(Going2::Failed(_))) => ("Couldn't go up", t.warn),
                            (_, Some(Going2::Paused)) => ("Paused", t.sub),
                            (_, Some(_)) => ("Waiting", t.sub),
                            (Marks { up: true, .. }, _) => (whereabouts(m, &t).2, if m.here { mix(t.sub, t.ink, 0.7) } else { t.sub }),
                            _ => ("On this PC", t.sub),
                        };
                        let in_ = if m.up { 44.0 } else { 24.0 };
                        text(p, pos2(x_where + in_, mid), Align2::LEFT_CENTER, s, 12.0, W::N, c, where_w - in_);
                    }
                    if m.up {
                        let (i, c, _) = whereabouts(m, &t);
                        icon(p, i, pos2(x_where + 32.0, mid), 15.0, c);
                        let at = Rect::from_min_max(pos2(x_where, b.top()), b.max);
                        ui.interact(at, q.id.with("where"), Sense::hover()).on_hover_text(opens(m, row.size));
                    }
                }
                self.row_events(e, ui, &q, &t, row, m);
                if boxed {
                    self.pick_box(ui, &t, pos2(b.left() + 27.0, b.center().y), row.id, &row.name, false);
                }
                if let Some(Going2::Failed(f)) = self.moving.get(&row.id).map(|x| &x.state) {
                    q.on_hover_text(f);
                }
            }
        });
        self.rows = rows;
    }

    // ---- wall ----

    fn lay_wall(&mut self, w: f32, zoom: f32) {
        self.cells.clear();
        const GAP: f32 = 4.0;
        let goal: f32 = if w > 900.0 { 150.0 } else { 122.0 } * zoom;
        let mut y = 4.0;
        let mut last = String::new();
        let mut head = None;
        let mut row: Vec<(usize, f32)> = vec![];
        let flush = |cells: &mut Vec<Cell>, y: &mut f32, row: &mut Vec<(usize, f32)>, full: bool| {
            if row.is_empty() {
                return;
            }
            let sum: f32 = row.iter().map(|r| r.1).sum();
            let room = w - GAP * (row.len() - 1) as f32;
            let h = if full { room / sum } else { goal.min(room / sum) };
            let mut x = 0.0;
            let tiles = row
                .drain(..)
                .map(|(i, a)| {
                    let t = (i, x, a * h);
                    x += a * h + GAP;
                    t
                })
                .collect();
            cells.push(Cell { y: *y, h, what: What::Tiles(tiles) });
            *y += h + GAP;
        };
        // Months only make sense one after the other.
        let by_month = self.sort.is_none_or(|s| s.0 == Col::Changed);
        for (i, r) in self.rows.iter().enumerate().filter(|r| r.1.is_media()) {
            let m = if by_month { show::month(r.modified) } else { String::new() };
            if m != last {
                flush(&mut self.cells, &mut y, &mut row, false);
                if !last.is_empty() {
                    y += 8.0;
                }
                head = Some(self.cells.len());
                self.cells.push(Cell { y, h: 30.0, what: What::Head(m.clone(), i..i) });
                y += 30.0;
                last = m;
            }
            if let Some(What::Head(_, l)) = head.and_then(|n: usize| self.cells.get_mut(n)).map(|c| &mut c.what) {
                l.end = i + 1;
            }
            let a = if r.facts.width > 0 { (r.facts.width as f32 / r.facts.height.max(1) as f32).clamp(0.55, 2.4) } else { 1.4 };
            row.push((i, a));
            let sum: f32 = row.iter().map(|r| r.1).sum();
            if sum * goal + GAP * (row.len() - 1) as f32 >= w {
                flush(&mut self.cells, &mut y, &mut row, true);
            }
        }
        flush(&mut self.cells, &mut y, &mut row, false);
    }

    fn wall(&mut self, app: &mut App, e: &Arc<Engine>, ui: &mut Ui, r: Rect) {
        let t = app.t;
        ui.painter().rect_filled(r, 0.0, app.ground(t.bg));
        let w = r.width() - 24.0;
        let key = (self.turn, View::Wall, w as i32);
        if self.cells_for != key {
            self.lay_wall(w, app.set.tile);
            self.cells_for = key;
        }
        let other = self.rows.iter().filter(|r| !r.dir && !r.is_media()).count();
        let total = self.cells.last().map_or(0.0, |c| c.y + c.h) + if other > 0 { 48.0 } else { 14.0 };
        let mut c = ui.new_child(egui::UiBuilder::new().max_rect(r));
        c.set_clip_rect(r.intersect(ui.clip_rect()));
        let cells = std::mem::take(&mut self.cells);
        let rows = std::mem::take(&mut self.rows);
        let mut area = egui::ScrollArea::vertical().id_salt(("wall", self.at.0, format!("{:?}{:?}", self.page, self.part))).auto_shrink(false);
        if let Some(c) = self.jump.take().and_then(|m| cells.iter().find(|c| matches!(&c.what, What::Head(s, _) if *s == m))) {
            area = area.vertical_scroll_offset((c.y - 6.0).max(0.0));
        }
        area.show_viewport(&mut c, |ui, vp| {
            ui.set_height(total);
            let o = ui.min_rect().min + vec2(12.0, 0.0);
            if let Some(id) = self.scroll_to.take()
                && let Some(c) = cells.iter().find(|c| c.what.has(&rows, id))
            {
                ui.scroll_to_rect(Rect::from_min_size(o + vec2(0.0, c.y), vec2(10.0, c.h)), None);
            }
            let first = cells.partition_point(|c| c.y + c.h < vp.top());
            for c in cells[first..].iter().take_while(|c| c.y < vp.bottom()) {
                match &c.what {
                    What::Head(s, l) => {
                        // The box moves the words aside, in line with those on the pictures.
                        let slide = ui.ctx().animate_bool_with_time(EId::unique(("month", s)), self.picking, 0.12);
                        let at = o + vec2(2.0 + 30.0 * slide, c.y + 17.0);
                        let g = text(ui.painter(), at, Align2::LEFT_CENTER, s, 13.0, W::M, t.ink, w - 32.0);
                        if self.picking {
                            self.month_box(ui, &t, Rect::from_min_max(pos2(o.x, o.y + c.y + 2.0), pos2(g.right() + 8.0, o.y + c.y + 30.0)), s, &rows[l.clone()]);
                        }
                    }
                    What::Tiles(l) => {
                        for (i, x, wide) in l {
                            let row = &rows[*i];
                            let b = Rect::from_min_size(o + vec2(*x, c.y), vec2(*wide, c.h));
                            let q = ui.interact(b, EId::unique(("row", row.id)), Sense::click_and_drag());
                            self.tile(app, e, ui, &t, b, row, 5.0.into(), false);
                            let m = e.marks(&[row.id])[0];
                            if self.sel.contains(&row.id) {
                                chosen(ui.painter(), b, &t);
                            } else if over(ui, b) {
                                let f = Rect::from_min_max(pos2(b.left(), b.bottom() - 26.0), b.max);
                                ui.painter().rect_filled(f, CornerRadius { sw: 5, se: 5, ..Default::default() }, Color32::from_black_alpha(150));
                                text(ui.painter(), pos2(f.left() + 7.0, f.center().y), Align2::LEFT_CENTER, &row.name, 11.5, W::N, Color32::WHITE, f.width() - 34.0);
                                if m.up {
                                    icon(ui.painter(), whereabouts(m, &DARK).0, pos2(f.right() - 14.0, f.center().y), 14.0, Color32::WHITE);
                                }
                            }
                            self.row_events(e, ui, &q, &t, row, m);
                            if self.boxed(ui, b) {
                                self.pick_box(ui, &t, b.min + vec2(17.0, 17.0), row.id, &row.name, true);
                            }
                        }
                    }
                    _ => {}
                }
            }
            if other > 0 {
                let y = o.y + total - 24.0;
                let s = format!("{} here", show::count(other, "other file", "other files"));
                let g = text(ui.painter(), pos2(o.x + 2.0, y), Align2::LEFT_CENTER, &s, 13.0, W::N, t.sub, w - 120.0);
                let label = "Show them";
                let b = Rect::from_min_size(pos2(g.right() + 4.0, y - 14.0), vec2(wide(ui, label), 28.0));
                if button_at(ui, &t, b, label, Kind::Link, true).clicked() {
                    app.set.view = View::List;
                    self.key = Key2::default();
                }
            }
        });
        self.cells = cells;
        self.rows = rows;
    }

    // ---- transfers ----

    fn transfers(&mut self, app: &mut App, _e: &Arc<Engine>, ui: &mut Ui, r: Rect) {
        let t = app.t;
        ui.painter().rect_filled(r, 0.0, app.ground(t.bg));
        if self.transfers.is_empty() {
            let c = r.center() - vec2(0.0, 24.0);
            ui.painter().circle_filled(c - vec2(0.0, 30.0), 34.0, mix(t.bg, t.accent, 0.14));
            check(ui.painter(), c - vec2(0.0, 30.0), 15.0, t.link);
            text(ui.painter(), c + vec2(0.0, 28.0), Align2::CENTER_CENTER, "All done", 16.0, W::M, t.ink, 300.0);
            text(ui.painter(), c + vec2(0.0, 50.0), Align2::CENTER_CENTER, "Everything on the shelf is in the channel.", 13.0, W::N, t.sub, 400.0);
            return;
        }
        let list = std::mem::take(&mut self.transfers);
        let mut c = ui.new_child(egui::UiBuilder::new().max_rect(r));
        c.set_clip_rect(r.intersect(ui.clip_rect()));
        egui::ScrollArea::vertical().id_salt("transfers").auto_shrink(false).show_rows(&mut c, 50.0, list.len(), |ui, range| {
            for x in &list[range] {
                let (b, _) = ui.allocate_exact_size(vec2(r.width(), 50.0), Sense::hover());
                let p = ui.painter();
                p.hline(b.x_range(), b.bottom() - 0.5, Stroke::new(1.0, mix(t.bg, t.line, 0.55)));
                let (col, i) = match (&x.state, &x.kind) {
                    (Going2::Failed(_), _) => (COLOURS[4], Ic::Warn),
                    (Going2::Now, Way::Up) => (t.button, Ic::Up),
                    (_, Way::Up) => (mix(t.button, t.bg, 0.5), Ic::Up),
                    (Going2::Now, _) => (COLOURS[2], Ic::Down),
                    _ => (mix(COLOURS[2], t.bg, 0.5), Ic::Down),
                };
                let c = pos2(b.left() + 34.0, b.center().y);
                disc(p, c, 34.0, col, i);
                let share = if x.size > 0 { x.done as f32 / x.size as f32 } else { 0.0 };
                if x.state == Going2::Now {
                    ring(p, c, 14.5, 2.0, share.clamp(0.01, 1.0), Th::ON);
                }
                let mut right = b.right() - 10.0;
                let mut put = |ui: &mut Ui, i: Ic, tip: &str, n: u64| {
                    right -= 32.0;
                    let q = Rect::from_min_size(pos2(right, b.center().y - 16.0), vec2(32.0, 32.0));
                    ui.push_id(n, |ui| icon_button(ui, &t, q, i, tip, t.sub).clicked()).inner
                };
                match x.kind {
                    Way::Up => {
                        if put(ui, Ic::Trash, "Don't upload, put in the trash", 1) {
                            self.acts.push(Act::Trash(vec![x.id]));
                        }
                    }
                    Way::Copy(n) => {
                        if put(ui, Ic::Close, "Stop saving this", 2) {
                            self.acts.push(Act::DropGet(n));
                        }
                    }
                    Way::Keep => {
                        if put(ui, Ic::Close, "Don't keep on this PC", 3) {
                            self.acts.push(Act::Unkeep(x.id));
                        }
                    }
                    Way::Seal => {
                        if put(ui, Ic::Close, "Don't encrypt this", 7) {
                            self.acts.push(Act::DontSeal(x.id));
                        }
                    }
                }
                match &x.state {
                    Going2::Failed(_) => {
                        if put(ui, Ic::Retry, "Try again", 4) {
                            self.acts.push(Act::Retry(x.id));
                        }
                    }
                    Going2::Paused if x.kind == Way::Up && !app.set.paused => {
                        if put(ui, Ic::Resume, "Go on", 5) {
                            self.acts.push(Act::Pause(x.id, false));
                        }
                    }
                    Going2::Now | Going2::Waiting if x.kind == Way::Up => {
                        if put(ui, Ic::Pause, "Pause this one", 6) {
                            self.acts.push(Act::Pause(x.id, true));
                        }
                    }
                    _ => {}
                }
                let left = b.left() + 62.0;
                let p = ui.painter();
                text(p, pos2(left, b.top() + 17.0), Align2::LEFT_CENTER, &x.name, 13.0, W::M, t.ink, right - left - 10.0);
                let (s, ink) = match &x.state {
                    Going2::Now if x.kind == Way::Seal => (format!("{}, to be encrypted", show::part_of(x.done, x.size)), t.link),
                    Going2::Waiting if x.kind == Way::Seal => (format!("{}, waiting to be encrypted", show::size(x.size)), t.sub),
                    Going2::Now if x.done == 0 && x.parts <= 1 => (format!("{}, starting", show::size(x.size)), t.link),
                    Going2::Now => (format!("{}{}", show::part_of(x.done, x.size), if x.parts > 1 { format!(", part {} of {}", x.part, x.parts) } else { String::new() }), t.link),
                    Going2::Waiting => (format!("{}, waiting", show::size(x.size)), t.sub),
                    Going2::Paused => (format!("{}, paused", show::part_of(x.done, x.size)), t.sub),
                    Going2::Failed(f) => (f.clone(), t.warn),
                };
                text(p, pos2(left, b.top() + 34.0), Align2::LEFT_CENTER, &s, 12.0, W::N, ink, right - left - 10.0);
            }
        });
        self.transfers = list;
    }

    // ---- right ----

    fn about(&mut self, app: &mut App, e: &Arc<Engine>, ui: &mut Ui, r: Rect) {
        let t = app.t;
        ui.painter().rect_filled(r, 0.0, if t.dark { t.side } else { t.bg });
        let head = Rect::from_min_size(r.min, vec2(r.width(), HEAD));
        ui.painter().hline(r.x_range(), head.bottom(), Stroke::new(1.0, if t.dark { t.rail } else { t.line }));
        let ids = self.chosen();
        text(ui.painter(), pos2(r.left() + 16.0, head.center().y), Align2::LEFT_CENTER, if ids.len() == 1 { "File info" } else { "Info" }, 14.0, W::M, t.ink, 160.0);
        if icon_button(ui, &t, Rect::from_center_size(pos2(r.right() - 24.0, head.center().y), vec2(34.0, 34.0)), Ic::Close, "Hide details", t.sub).clicked() {
            app.set.about = false;
        }
        let r = r.shrink2(vec2(14.0, 0.0));
        let mut y = head.bottom() + 16.0;
        if let [one] = ids[..]
            && let Some(row) = self.rows.iter().find(|x| x.id == one).cloned()
            && !row.dir
        {
            let h = if row.is_page() { 200.0 } else if row.is_media() || row.kind == Sort::Sound { 150.0 } else { 0.0 };
            if h > 0.0 {
                let b = Rect::from_min_size(pos2(r.left(), y), vec2(r.width(), h));
                self.tile(app, e, ui, &t, b, &row, 10.0.into(), row.kind == Sort::Video);
                y += h + 12.0;
            } else {
                disc(ui.painter(), pos2(r.center().x, y + 32.0), 64.0, row.look.0, row.look.1);
                y += 76.0;
            }
            let g = wrapped(ui.painter(), &row.name, 15.0, W::M, t.ink, r.width(), 3);
            let w = g.size();
            ui.painter().galley(pos2(r.center().x - r.width() / 2.0, y), g, t.ink);
            y += w.y + 10.0;
            let m = e.marks(&[row.id])[0];
            let mut f: Vec<(&str, String)> = vec![("Kind", show::kind_name(row.kind).into()), ("Size", show::size(row.size))];
            if row.facts.width > 0 {
                f.push(("Picture", format!("{} × {}", row.facts.width, row.facts.height)));
            }
            if row.facts.length > 0 {
                f.push(("Length", show::length(row.facts.length / 1000)));
            }
            f.push(("Changed", show::full(row.modified)));
            f.push(("Added", show::full(row.added)));
            f.push(("In the channel", if m.up { if row.parts > 1 { format!("{} parts", row.parts) } else { "Yes".into() } } else { "Not yet".into() }));
            if m.open {
                f.push(("Encrypted", "No".into()));
            }
            f.push(("On this PC", if m.original { "Yes, the original" } else if m.keep && m.here { "Yes, kept" } else if m.keep { "On its way" } else if m.here && m.up { "Yes, a copy" } else if m.here { "Yes" } else { "No, cloud only" }.into()));
            y = self.facts(ui, &t, r, y, &f) + 14.0;
            let trash = row.trashed != 0;
            if !trash && button_at(ui, &t, Rect::from_min_size(pos2(r.left(), y), vec2(r.width(), 36.0)), "Open", Kind::Main, true).clicked() {
                self.acts.push(Act::Open(row.id));
            }
            y += 42.0;
            if !trash && button_at(ui, &t, Rect::from_min_size(pos2(r.left(), y), vec2(r.width(), 36.0)), if m.keep { "Don't keep on this PC" } else { "Keep on this PC" }, Kind::Soft, true).clicked() {
                self.acts.push(Act::Keep(vec![row.id], !m.keep));
            }
            y += 42.0;
            if !trash && m.open && e.can_seal(&[row.id]) && button_at(ui, &t, Rect::from_min_size(pos2(r.left(), y), vec2(r.width(), 36.0)), "Encrypt", Kind::Soft, true).clicked() {
                self.acts.push(Act::Seal(vec![row.id]));
            }
            return;
        }
        // The folder, or the pile.
        let (name, look, folder) = match self.page {
            Page::Shelf => match e.look(|ix| ix.get(self.at.0).cloned()) {
                Some(i) => (i.name.clone(), show::folder(&i), Some(i.id)),
                None => (self.top_name().into(), (COLOURS[0], self.top().1), Some(Id::ROOT)),
            },
            Page::Only(p) => (
                p.name().to_string(),
                match p {
                    Pile::Video => (COLOURS[1], Ic::Film),
                    Pile::Photos => (COLOURS[2], Ic::Photo),
                    Pile::Docs => (COLOURS[5], Ic::Doc),
                    Pile::Music => (COLOURS[6], Ic::Music),
                },
                None,
            ),
            Page::Recent => ("Recent".into(), (COLOURS[5], Ic::Clock), None),
            _ => ("Trash".into(), (COLOURS[7], Ic::Trash), None),
        };
        badge(ui.painter(), pos2(r.center().x, y + 34.0), 68.0, look.0, look.1);
        y += 82.0;
        text(ui.painter(), pos2(r.center().x, y + 6.0), Align2::CENTER_CENTER, &name, 16.0, W::M, t.ink, r.width());
        let s = match folder {
            Some(Id::ROOT) if self.cloud => self.total(),
            Some(f) => self.sums.lock().of.get(&f).cloned().unwrap_or_default(),
            None => Sum { files: self.rows.len(), size: self.rows.iter().map(|r| r.size).sum(), ..Default::default() },
        };
        text(ui.painter(), pos2(r.center().x, y + 26.0), Align2::CENTER_CENTER, &if s.files == 0 { "No files".to_string() } else { format!("{}, {}", show::count(s.files, "file", "files"), show::size(s.size)) }, 13.0, W::N, t.sub, r.width());
        y += 46.0;
        let Some(folder) = folder else {
            let mut f = vec![];
            if self.page == Page::Trash {
                para(ui.painter(), pos2(r.left(), y), "Files in the trash still take up room in the channel. Put them back or delete them for good.", 13.0, W::N, t.sub, r.width());
            } else {
                let here: u64 = self.rows.iter().filter(|r| r.facts.length > 0).map(|r| r.facts.length as u64 / 1000).sum();
                if here > 0 {
                    f.push(("Playing time", show::wait(here)));
                }
                if let Some(b) = self.rows.iter().max_by_key(|r| r.size) {
                    f.push(("Largest", show::size(b.size)));
                }
                self.facts(ui, &t, r, y, &f);
            }
            return;
        };
        let changes = self.key.changes;
        if let Some(n) = self.facts_new.lock().take() {
            self.facts_busy = false;
            if n.1 == folder {
                self.facts = Some(n);
            }
        }
        // An original that's gone, or there again, changes what's on this PC.
        let near = e.near_turn.load(Relaxed);
        let turned = near != self.near_seen && !self.facts_busy;
        if turned {
            self.near_seen = near;
        }
        let other = self.facts.as_ref().is_none_or(|f| f.1 != folder);
        // Many are counted outside of the window's thread.
        if s.files > 2000 {
            if !self.facts_busy && self.facts.as_ref().is_none_or(|f| f.0 != changes || other || turned) {
                self.facts_busy = true;
                let (e, out, ctx, whole) = (e.clone(), self.facts_new.clone(), ui.ctx().clone(), self.cloud);
                app.rt.spawn_blocking(move || {
                    let n = folder_facts(&e, folder, whole);
                    *out.lock() = Some((changes, folder, n));
                    ctx.request_repaint();
                });
            }
            if other {
                self.facts = Some((u64::MAX, folder, FolderFacts::default()));
            }
        } else if other || turned || self.facts.as_ref().is_some_and(|f| f.0 != changes) && self.built.is_some_and(|b| b.elapsed().as_millis() < 20) {
            self.facts = Some((changes, folder, folder_facts(e, folder, self.cloud)));
        }
        let f = self.facts.as_ref().expect("just made").2.clone();
        if !f.stills.is_empty() {
            let w = (r.width() - 8.0) / 3.0;
            for (n, s) in f.stills.iter().enumerate() {
                let b = Rect::from_min_size(pos2(r.left() + (n % 3) as f32 * (w + 4.0), y + (n / 3) as f32 * 58.0), vec2(w, 54.0));
                let q = ui.interact(b, EId::unique(("still", s.id)), Sense::click());
                self.tile(app, e, ui, &t, b, &Row { facts: Facts::default(), kind: Sort::Picture, ..s.clone() }, 6.0.into(), false);
                named(&q, &s.name);
                if q.hovered() {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                }
                if q.clicked() {
                    self.acts.push(Act::Open(s.id));
                }
            }
            y += f.stills.len().div_ceil(3) as f32 * 58.0 + 8.0;
        }
        let mut lines: Vec<(&str, String)> = f
            .kinds
            .iter()
            .map(|(k, n)| {
                let name = match k {
                    Sort::Video => "Videos",
                    Sort::Picture => "Photos",
                    Sort::Sound => "Music",
                    Sort::Document => "Documents",
                    Sort::Archive => "Archives",
                    Sort::Code => "Code",
                    Sort::Other => "Other files",
                };
                (name, show::number(*n))
            })
            .collect();
        lines.push(("On this PC", if f.here > 0 { show::size(f.here) } else { "Nothing".into() }));
        y = self.facts(ui, &t, r, y, &lines) + 14.0;
        if folder != Id::ROOT && s.files > 0 {
            if button_at(ui, &t, Rect::from_min_size(pos2(r.left(), y), vec2(r.width(), 36.0)), if f.kept { "Don't keep on this PC" } else { "Keep on this PC" }, Kind::Soft, true).clicked() {
                self.acts.push(Act::Keep(vec![folder], !f.kept));
            }
            y += 42.0;
        }
        if folder != Id::ROOT {
            y = self.sync_told(e, ui, &t, r, y, folder);
        }
        if app.shows_folder() && button_at(ui, &t, Rect::from_min_size(pos2(r.left(), y), vec2(r.width(), 36.0)), "Show in file manager", Kind::Soft, true).clicked() {
            super::open_outside(app.set.folder.join(e.look(|ix| ix.path(folder))));
        }
    }

    /// Whether what changes in this folder here goes up, in plain words.
    fn sync_told(&mut self, e: &Engine, ui: &mut Ui, t: &Th, r: Rect, y: f32, folder: Id) -> f32 {
        let s = self.sync_of(e, folder);
        let often = |p: &std::path::Path| match e.pace_of(p) {
            Pace::Always => "by themselves",
            Pace::Hourly => "every hour",
            Pace::Daily => "once a day",
        };
        let (head, words) = match &s {
            Some((p, false)) => ("Synced".to_string(), format!("New and changed files in {} go up {}.", super::nice(p), often(p))),
            Some((p, true)) => ("Synced".to_string(), format!("As part of {}: new and changed files go up {}.", super::nice(p), often(p))),
            None => ("Not synced".to_string(), "What's in here was copied once. Later changes on this PC don't go up.".into()),
        };
        let w = r.width() - 24.0;
        let button = match s {
            None => Some(("Sync from this PC…", Act::Sync(folder))),
            Some((p, false)) => Some(("Stop syncing", Act::Unsync(p))),
            _ => None,
        };
        let g = wrapped(ui.painter(), &words, 12.5, W::N, t.sub, w, 5);
        let b = Rect::from_min_size(pos2(r.left(), y + 4.0), vec2(r.width(), 40.0 + g.size().y + if button.is_some() { 44.0 } else { 6.0 }));
        ui.painter().rect_filled(b, 10.0, t.soft.gamma_multiply(0.6));
        let on = head == "Synced";
        icon(ui.painter(), if on { Ic::Sync } else { Ic::Copy }, pos2(b.left() + 21.0, b.top() + 19.0), 16.0, if on { COLOURS[2] } else { t.sub });
        text(ui.painter(), pos2(b.left() + 37.0, b.top() + 19.0), Align2::LEFT_CENTER, &head, 13.0, W::M, t.ink, w - 26.0);
        let down = b.top() + 34.0 + g.size().y;
        ui.painter().galley(pos2(b.left() + 12.0, b.top() + 34.0), g, t.sub);
        if let Some((label, a)) = button
            && button_at(ui, t, Rect::from_min_size(pos2(b.left() + 12.0, down + 8.0), vec2(w, 32.0)), label, Kind::Soft, true).clicked()
        {
            self.acts.push(a);
        }
        b.bottom() + 8.0
    }

    fn facts(&self, ui: &Ui, t: &Th, r: Rect, mut y: f32, f: &[(&str, String)]) -> f32 {
        let p = ui.painter();
        for (n, (k, v)) in f.iter().enumerate() {
            if n > 0 {
                p.hline(r.x_range(), y, Stroke::new(1.0, t.line));
            }
            let g = text(p, pos2(r.left() + 2.0, y + 15.0), Align2::LEFT_CENTER, k, 13.0, W::N, t.sub, 120.0);
            text(p, pos2(r.right() - 2.0, y + 15.0), Align2::RIGHT_CENTER, v, 13.0, W::N, t.ink, r.right() - g.right() - 12.0);
            y += 30.0;
        }
        y
    }

    // ---- dragging ----

    fn drag(&mut self, app: &App, ui: &Ui) {
        let Some(l) = &self.dragging else { return };
        let t = app.t;
        let ctx = ui.ctx();
        let Some(at) = ctx.pointer_hover_pos() else { return };
        if ctx.input(|i| i.pointer.any_released() || !i.pointer.any_down()) {
            let l = self.dragging.take().expect("just seen");
            if let Some(to) = self.drop_on
                && !l.contains(&to)
            {
                self.acts.push(if self.albums.1.iter().any(|a| a.0 == to) { Act::AddTo(l, to) } else { Act::MoveTo(l, to) });
            }
            return;
        }
        ctx.set_cursor_icon(if self.drop_on.is_some() { egui::CursorIcon::Grabbing } else { egui::CursorIcon::Grab });
        let name = if let [one] = l[..] { self.rows.iter().find(|r| r.id == one).map_or(String::new(), |r| r.name.clone()) } else { format!("{} files", l.len()) };
        let p = ctx.layer_painter(egui::LayerId::new(egui::Order::Tooltip, EId::unique("dragged")));
        let g = line(&p, &name, 13.0, W::M, Th::ON, 260.0);
        let b = Rect::from_min_size(at + vec2(12.0, 8.0), vec2(g.size().x + 22.0, 28.0));
        p.rect_filled(b, 9.0, t.button);
        text(&p, b.center(), Align2::CENTER_CENTER, &name, 13.0, W::M, Th::ON, 260.0);
    }

    fn drop_sign(&self, e: &Engine, ui: &Ui, r: Rect, t: &Th) {
        let p = ui.ctx().layer_painter(egui::LayerId::new(egui::Order::Foreground, EId::unique("dropping")));
        p.rect_filled(r, 0.0, t.chat.gamma_multiply(0.92));
        let b = r.shrink(16.0);
        p.rect_filled(b, 16.0, t.accent.gamma_multiply(0.10));
        let c: Vec<egui::Pos2> = vec![b.left_top(), b.right_top(), b.right_bottom(), b.left_bottom(), b.left_top()];
        p.extend(egui::Shape::dashed_line(&c, Stroke::new(2.0, t.accent), 8.0, 6.0));
        icon(&p, Ic::Up, r.center() - vec2(0.0, 30.0), 44.0, t.link);
        let name = e.look(|ix| ix.get(self.folder()).map(|i| i.name.clone())).unwrap_or(self.top_name().into());
        text(&p, r.center() + vec2(0.0, 16.0), Align2::CENTER_CENTER, &format!("Let go to add to {name}"), 17.0, W::M, t.ink, r.width() - 60.0);
        text(&p, r.center() + vec2(0.0, 40.0), Align2::CENTER_CENTER, "It's copied once. Later changes on this PC don't go up.", 13.0, W::N, t.sub, r.width() - 60.0);
    }

    pub fn let_go(&mut self) {
        self.sel.clear();
    }
    pub fn drop_album(&mut self, e: &Engine, id: Id) {
        e.delete_album(id);
    }

    pub fn push(&mut self, a: Act) {
        self.acts.push(a);
    }
}

impl What {
    fn list(&self) -> Vec<usize> {
        match self {
            What::File(i) | What::One(i, _) => vec![*i],
            What::Album(l) => l.clone(),
            What::Tiles(l) => l.iter().map(|x| x.0).collect(),
            _ => vec![],
        }
    }
    fn ids(&self, rows: &[Row]) -> Vec<Id> {
        self.list().into_iter().map(|i| rows[i].id).collect()
    }
    fn has(&self, rows: &[Row], id: Id) -> bool {
        self.list().into_iter().any(|i| rows[i].id == id)
    }
}

/// The files that were added last, newest first.
fn newest(p: &Peek, most: usize) -> Vec<Row> {
    let ix = p.index();
    let mut l: Vec<&Item> = ix.all().filter(|i| !i.is_dir() && i.trashed == 0).collect();
    let order = |a: &&Item, b: &&Item| b.added.cmp(&a.added).then_with(|| natural(&a.name, &b.name));
    // Some more, for those in deleted or hidden folders.
    if l.len() > 2 * most + 100 {
        l.select_nth_unstable_by(2 * most + 99, order);
        l.truncate(2 * most + 100);
    }
    l.sort_by(order);
    l.into_iter().filter(|i| !ix.in_trash(i.id) && !ix.chain(i.id).first().is_some_and(|t| hidden(t))).take(most).map(|i| Row::new(p, i, true)).collect()
}
fn lately(e: &Engine, n: usize) -> Vec<Row> {
    e.peek(|p| newest(p, n))
}

fn folder_facts(e: &Engine, folder: Id, whole: bool) -> FolderFacts {
    let (mut rows, ids, mut f) = e.peek(|p| {
        let ix = p.index();
        let ids: Vec<Id> = if folder == Id::ROOT && whole {
            ix.all().filter(|i| !i.is_dir() && i.trashed == 0 && !ix.in_trash(i.id)).map(|i| i.id).collect()
        } else if folder == Id::ROOT { ix.children(folder).filter(|i| !i.is_dir()).map(|i| i.id).collect() } else { ix.below(folder).into_iter().filter(|i| ix.get(*i).is_some_and(|i| !i.is_dir())).collect() };
        let mut kinds: Vec<(Sort, usize)> = vec![];
        let mut rows = vec![];
        for i in ids.iter().filter_map(|i| ix.get(*i)) {
            let k = media::kind(&i.name);
            match kinds.iter_mut().find(|x| x.0 == k) {
                Some(x) => x.1 += 1,
                None => kinds.push((k, 1)),
            }
            if matches!(k, Sort::Picture | Sort::Video) && p.content(i.id).is_some_and(|c| c.facts.width > 0) {
                rows.push(Row::new(p, i, false));
            }
        }
        kinds.sort_by_key(|k| std::cmp::Reverse(k.1));
        let kept = !ids.is_empty() && ids.iter().all(|i| p.keep(*i));
        (rows, ids, FolderFacts { kinds, kept, ..Default::default() })
    });
    rows.sort_by_key(|r| -r.added);
    rows.truncate(6);
    f.stills = rows;
    f.here = e.held(&ids);
    f
}

/// Letters by letter, but numbers by what they're worth.
fn natural(a: &str, b: &str) -> std::cmp::Ordering {
    let (mut x, mut y) = (a.chars().peekable(), b.chars().peekable());
    loop {
        match (x.peek().copied(), y.peek().copied()) {
            (None, None) => return a.cmp(b),
            (None, _) => return std::cmp::Ordering::Less,
            (_, None) => return std::cmp::Ordering::Greater,
            (Some(p), Some(q)) if p.is_ascii_digit() && q.is_ascii_digit() => {
                let take = |i: &mut std::iter::Peekable<std::str::Chars>| {
                    let mut n = String::new();
                    while let Some(c) = i.next_if(|c| c.is_ascii_digit()) {
                        n.push(c);
                    }
                    n.trim_start_matches('0').to_string()
                };
                let (m, n) = (take(&mut x), take(&mut y));
                let o = m.len().cmp(&n.len()).then_with(|| m.cmp(&n));
                if o.is_ne() {
                    return o;
                }
            }
            (Some(p), Some(q)) => {
                let o = p.to_lowercase().cmp(q.to_lowercase());
                if o.is_ne() {
                    return o;
                }
                x.next();
                y.next();
            }
        }
    }
}

/// How many pictures are in each line of an album.
/// What can be done with a folder.
fn folder_items(e: &Engine, ui: &mut Ui, t: &Th, i: &Item, mounted: bool, synced: Option<(std::path::PathBuf, bool)>) -> Option<Act> {
    let mut a = None;
    if item(ui, t, Ic::Pin, if i.pinned { "Unpin" } else { "Pin to the top" }) {
        a = Some(Act::Pin(i.id, !i.pinned));
    }
    if item(ui, t, Ic::Pen, "Rename") {
        a = Some(Act::Rename(i.id));
    }
    if item(ui, t, Ic::Star, "Colour and picture") {
        a = Some(Act::Look(i.id));
    }
    gap(ui, t);
    match synced {
        None => {
            if item(ui, t, Ic::Sync, "Sync from this PC…") {
                a = Some(Act::Sync(i.id));
            }
        }
        Some((p, false)) => {
            if item(ui, t, Ic::Sync, "Sync now") {
                a = Some(Act::SyncNow(p.clone()));
            }
            if item(ui, t, Ic::Close, "Stop syncing") {
                a = Some(Act::Unsync(p));
            }
        }
        // That's for the folder it's a part of.
        Some((_, true)) => {}
    }
    if mounted && item(ui, t, Ic::Folder, "Show in file manager") {
        a = Some(Act::Reveal(i.id));
    }
    if item(ui, t, Ic::Down, "Save a copy…") {
        a = Some(Act::Copy(vec![i.id]));
    }
    if item(ui, t, Ic::Screen, "Keep on this PC") {
        a = Some(Act::Keep(vec![i.id], true));
    }
    if item(ui, t, Ic::Cloud, "Free up space here") {
        a = Some(Act::Free(vec![i.id]));
    }
    if e.can_seal(&[i.id]) && item(ui, t, Ic::Lock, "Encrypt what's in it") {
        a = Some(Act::Seal(vec![i.id]));
    }
    gap(ui, t);
    if item_c(ui, t, Ic::Trash, "Delete", t.danger) {
        a = Some(Act::Trash(vec![i.id]));
    }
    a
}

fn album_lines(n: usize) -> Vec<usize> {
    let lines = if n == 4 { 2 } else { n.div_ceil(3) };
    (0..lines).map(|i| n / lines + (i < n % lines) as usize).collect()
}

fn wrapped(p: &Painter, s: &str, size: f32, w: W, c: Color32, width: f32, lines: usize) -> Arc<egui::Galley> {
    if right_to_left(s) {
        return line(p, s, size, w, c, width);
    }
    let mut job = egui::text::LayoutJob::simple(s.into(), font(size, w), c, width);
    job.wrap.max_rows = lines;
    job.wrap.break_anywhere = !s.contains(' ');
    p.layout_job(job)
}

/// A heart, filled or only its line.
pub fn heart(p: &Painter, c: egui::Pos2, size: f32, full: bool, ink: Color32) {
    if full {
        // Two balls and what's below them.
        let k = size / 24.0;
        for x in [-4.6, 4.6] {
            p.circle_filled(c + vec2(x, -3.2) * k, 5.6 * k, ink);
        }
        p.add(egui::Shape::convex_polygon(vec![c + vec2(-9.4, -0.6) * k, c + vec2(0.0, -4.0) * k, c + vec2(9.4, -0.6) * k, c + vec2(0.0, 9.6) * k], ink, Stroke::NONE));
    } else {
        icon(p, Ic::Heart, c, size, ink);
    }
}

pub fn bar(p: &Painter, r: Rect, share: f32, t: &Th) {
    p.rect_filled(r, r.height() / 2.0, if t.dark { mix(t.side, t.ink, 0.13) } else { mix(t.line, t.sub, 0.15) });
    let w = (r.width() * share.clamp(0.0, 1.0)).max(r.height());
    p.rect_filled(Rect::from_min_size(r.min, vec2(w, r.height())), r.height() / 2.0, t.accent);
}

/// Whether something in the channel opens right away, or is downloaded first:
/// a sign, its colour, and the words.
fn whereabouts(m: Marks, t: &Th) -> (Ic, Color32, &'static str) {
    match m {
        // Green, as the other clouds have it for what's at hand.
        Marks { here: true, keep, .. } => (Ic::Screen, if t.dark { Color32::from_rgb(0x6c, 0xcb, 0x83) } else { Color32::from_rgb(0x2b, 0x8a, 0x45) }, if keep { "Kept on this PC" } else { "On this PC" }),
        Marks { keep: true, .. } => (Ic::Get, t.link, "Coming to this PC"),
        _ => (Ic::Get, t.sub, "Cloud only"),
    }
}
/// The sign of a file that isn't encrypted.
pub(super) fn unlocked(ui: &Ui, t: &Th, at: egui::Pos2, q: &Response) {
    icon(ui.painter(), Ic::Unlock, at, 13.5, t.sub);
    ui.interact(Rect::from_center_size(at, vec2(18.0, 22.0)), q.id.with("open"), Sense::hover()).on_hover_text("Not encrypted: it's in the channel as it was sent.");
}
/// The same, for when someone points at it.
fn opens(m: Marks, size: u64) -> String {
    match m {
        Marks { original: true, .. } => "Opens right away: the original is still on this PC.".into(),
        Marks { here: true, .. } => "Opens right away: a copy is on this PC.".into(),
        _ => format!("Has to be downloaded to open ({}).", show::size(size)),
    }
}

/// The top of a page, as wide as `r`.
fn sheet(p: &Painter, tex: &egui::TextureHandle, r: Rect, round: CornerRadius, dark: bool) {
    let s = tex.resolution_vec2();
    // As much of it as fits in there; wide ones from the middle.
    let k = (r.width() / s.x).max(r.height() / s.y);
    let part = vec2(r.width() / k / s.x, r.height() / k / s.y);
    let uv = Rect::from_min_size(pos2((1.0 - part.x) / 2.0, 0.0), part);
    p.add(egui::epaint::RectShape::filled(r, round, if dark { Color32::from_gray(224) } else { Color32::WHITE }).with_texture(tex.id(), uv));
    p.rect_stroke(r, round, Stroke::new(1.0, Color32::from_black_alpha(35)), StrokeKind::Inside);
}

pub fn check(p: &Painter, c: egui::Pos2, k: f32, ink: Color32) {
    p.add(egui::Shape::line(vec![c + vec2(-0.75, 0.05) * k, c + vec2(-0.2, 0.6) * k, c + vec2(0.8, -0.55) * k], Stroke::new((k * 0.24).max(1.6), ink)));
}

pub fn play(p: &Painter, c: egui::Pos2, k: f32, ink: Color32) {
    p.add(egui::Shape::convex_polygon(vec![c + vec2(-0.65, -1.0) * k, c + vec2(1.05, 0.0) * k, c + vec2(-0.65, 1.0) * k], ink, Stroke::NONE));
}

/// A picture that's chosen.
fn chosen(p: &Painter, r: Rect, t: &Th) {
    p.rect_filled(r, 5.0, t.button.gamma_multiply(0.35));
    p.rect_stroke(r, 5.0, Stroke::new(2.5, t.accent), StrokeKind::Inside);
}

/// Under the pointer, also where something else on it is.
pub fn over(ui: &Ui, r: Rect) -> bool {
    ui.is_enabled() && ui.rect_contains_pointer(r)
}

/// Opens the file manager with this file chosen.
fn reveal(p: &std::path::Path) {
    use std::process::{Command, Stdio};
    let uri: String = p.to_string_lossy().bytes().map(|b| if b.is_ascii_alphanumeric() || b"/-_.~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect();
    let ok = Command::new("dbus-send").args(["--session", "--print-reply", "--reply-timeout=4000", "--dest=org.freedesktop.FileManager1", "/org/freedesktop/FileManager1", "org.freedesktop.FileManager1.ShowItems"]).arg(format!("array:string:file://{uri}")).arg("string:").stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn();
    let p = p.to_path_buf();
    std::thread::spawn(move || {
        if !ok.is_ok_and(|mut c| c.wait().is_ok_and(|s| s.success()))
            && let Some(d) = p.parent()
        {
            super::open_outside(d);
        }
    });
}

#[cfg(test)]
mod tests {
    #[test]
    fn numbers_in_names_sort_by_value() {
        let mut v = ["ep 10", "ep 9", "Ep 1", "a", "ep 010b", "B"];
        v.sort_by(|a, b| super::natural(a, b));
        assert_eq!(v, ["a", "B", "Ep 1", "ep 9", "ep 10", "ep 010b"]);
    }
}
