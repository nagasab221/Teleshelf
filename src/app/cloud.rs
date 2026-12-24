//! The other look: places on a slim strip, a column for the folders, files as cards.

use super::*;

pub const RAIL: f32 = 68.0;
pub const SIDE: f32 = 228.0;
const LEAST: f32 = 170.0;
const LINE: f32 = 31.0;
const GAP: f32 = 12.0;
const CARD: f32 = 160.0;
const FOLDER: f32 = 58.0;
/// A folder with more folders than the first shows only so many as the second, until asked.
const MANY: usize = 20;
const FIRST: usize = 15;

/// The folders that are to be seen on the left.
#[derive(Default)]
pub struct Tree {
    key: Option<(u64, Id, u32)>,
    open: HashSet<Id>,
    /// Folders with very many in them, of which all are shown.
    all: HashSet<Id>,
    /// Goes up when something is opened or closed.
    turn: u32,
    lines: Vec<Branch>,
    /// Where we are, from the top.
    path: Vec<Id>,
    /// The folders at the top, and the top itself.
    top: Vec<Id>,
}

struct Branch {
    /// A folder, or the one that has more than are shown.
    item: Item,
    deep: usize,
    /// There are folders in it, and they're shown.
    more: Option<bool>,
    /// How many aren't shown. Then it's the line that shows them.
    rest: usize,
}

impl Tree {
    /// Opens a folder and closes the ones next to it, so that the list stays short.
    fn unfold(&mut self, ix: &crate::index::Index, id: Id) {
        if let Some(i) = ix.get(id) {
            for c in ix.children(i.parent).filter(|c| c.id != id) {
                self.open.remove(&c.id);
                self.all.remove(&c.id);
            }
        }
        self.open.insert(id);
        self.turn += 1;
    }

    fn fold(&mut self, id: Id) {
        self.open.remove(&id);
        self.all.remove(&id);
        self.turn += 1;
    }

    fn build(&mut self, e: &Engine, at: Id) {
        if self.key == Some((e.changes(), at, self.turn)) {
            return;
        }
        let changes = e.changes();
        e.look(|ix| {
            // Where we are can be seen.
            if self.key.is_none_or(|k| k.1 != at) {
                self.path = ix.chain(at).iter().map(|i| i.id).collect();
                for id in self.path.clone().into_iter().rev().skip(1).rev() {
                    self.unfold(ix, id);
                }
            }
            let dirs = |of: Id| {
                let mut l: Vec<Item> = ix.children(of).filter(|i| i.is_dir() && !hidden(i)).cloned().collect();
                l.sort_by(|a, b| b.pinned.cmp(&a.pinned).then_with(|| natural(&a.name, &b.name)));
                l
            };
            self.lines.clear();
            let mut todo: Vec<(Item, usize, usize)> = dirs(Id::ROOT).into_iter().rev().map(|i| (i, 0, 0)).collect();
            self.top = todo.iter().map(|i| i.0.id).chain([Id::ROOT]).collect();
            while let Some((i, deep, rest)) = todo.pop() {
                if rest > 0 {
                    self.lines.push(Branch { item: i, deep, more: None, rest });
                    continue;
                }
                let more = ix.children(i.id).any(|c| c.is_dir()).then(|| self.open.contains(&i.id));
                if more == Some(true) {
                    let mut l = dirs(i.id);
                    let n = l.len();
                    if n > MANY && !self.all.contains(&i.id) && !l[FIRST..].iter().any(|c| self.path.contains(&c.id)) {
                        l.truncate(FIRST);
                        todo.push((i.clone(), deep + 1, n - FIRST));
                    }
                    todo.extend(l.into_iter().rev().map(|c| (c, deep + 1, 0)));
                }
                self.lines.push(Branch { item: i, deep, more, rest: 0 });
            }
        });
        self.key = Some((changes, at, self.turn));
    }
}

impl Files {
    /// What this look calls the place outside all folders.
    pub(in crate::app) fn top_name(&self) -> &'static str {
        if self.cloud { "All files" } else { "Quick drop" }
    }

    pub(super) fn total(&self) -> Sum {
        let s = self.sums.lock().clone();
        self.tree.top.iter().filter_map(|i| s.of.get(i)).fold(Sum::default(), |a, s| Sum { files: a.files + s.files, size: a.size + s.size, ..a })
    }

    /// The slim strip at the very left.
    pub(super) fn places(&mut self, app: &mut App, e: &Arc<Engine>, ui: &mut Ui, r: Rect) {
        let t = app.t;
        if icon_button(ui, &t, Rect::from_center_size(pos2(r.center().x, r.top() + 27.0), vec2(38.0, 34.0)), Ic::Menu, "Menu", t.rail_ink).clicked() {
            self.drawer = true;
        }
        let doing = self.doing(app, e).filter(|d| d.left > 0);
        let top: [(&str, Ic, Page); 6] = [("Files", Ic::Home, Page::Shelf), ("Recent", Ic::Clock, Page::Recent), ("Photos", Ic::Photo, Page::Only(Pile::Photos)), ("Videos", Ic::Film, Page::Only(Pile::Video)), ("Docs", Ic::Doc, Page::Only(Pile::Docs)), ("Music", Ic::Music, Page::Only(Pile::Music))];
        let low: [(&str, Ic, Page); 2] = [("Trash", Ic::Trash, Page::Trash), ("Settings", Ic::Gear, Page::Prefs)];
        // In a low window there's room for the pictures only.
        let room = r.height() - 52.0 - 6.0;
        let tall = (room / (top.len() + low.len() + doing.is_some() as usize) as f32).min(52.0);
        let words = tall >= 44.0;
        let tile = |ui: &mut Ui, y: f32, name: &str, on: bool| {
            let b = Rect::from_min_size(pos2(r.left(), y), vec2(r.width(), tall)).shrink2(vec2(5.0, 1.0));
            let q = ui.interact(b, EId::unique(("rail", name)), Sense::click());
            let h = ui.ctx().animate_bool_with_time(q.id, q.hovered() || q.has_focus(), 0.1);
            if q.hovered() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            }
            ui.painter().rect_filled(b, 10.0, if on { t.sel } else { mix(t.rail, Color32::WHITE, h * 0.07) });
            (q, b, if on { Color32::WHITE } else { mix(t.rail_ink, t.rail_on, h * 0.35) })
        };
        let mid = |b: Rect| pos2(b.center().x, if words { b.top() + 18.0 } else { b.center().y });
        let word = |ui: &Ui, b: Rect, s: &str, ink: Color32| {
            if words {
                text(ui.painter(), pos2(b.center().x, b.bottom() - 11.0), Align2::CENTER_CENTER, s, 11.0, W::M, ink, r.width() - 8.0);
            }
        };
        let end = r.bottom() - 6.0 - tall * low.len() as f32;
        let all = top.iter().enumerate().map(|(n, p)| (r.top() + 52.0 + n as f32 * tall, p)).chain(low.iter().enumerate().map(|(n, p)| (end + n as f32 * tall, p)));
        for (y, &(name, i, page)) in all {
            let (q, b, ink) = tile(ui, y, name, self.page == page);
            icon(ui.painter(), i, mid(b), 20.0, ink);
            word(ui, b, name, ink);
            named(&q, name);
            if page == Page::Shelf && self.dragging.is_some() && ui.rect_contains_pointer(b) {
                self.drop_on = Some(Id::ROOT);
                ui.painter().rect_stroke(b, 10.0, Stroke::new(2.0, t.accent), StrokeKind::Inside);
            }
            if q.clicked() {
                self.acts.push(if page == Page::Shelf { Act::Go(Id::ROOT) } else { Act::Page(page) });
            }
            if !words {
                q.on_hover_text(name);
            }
        }

        let Some(d) = doing else { return };
        let (q, b, _) = tile(ui, end - tall, "transfers", self.page == Page::Transfers);
        let at = mid(b);
        let share = ui.ctx().animate_value_with_time(EId::unique("ring"), d.share_of_all(), 0.4);
        let p = ui.painter();
        p.circle_stroke(at, 13.0, Stroke::new(3.0, mix(t.rail, t.rail_ink, 0.35)));
        if share > 0.0 {
            let n = (share * 60.0).ceil().max(2.0);
            let round = (0..=n as usize).map(|k| at + 13.0 * egui::Vec2::angled(std::f32::consts::TAU * (share * k as f32 / n - 0.25))).collect();
            p.add(egui::Shape::line(round, Stroke::new(3.0, t.rail_on)));
        }
        let i = if app.set.paused { Ic::Pause } else if d.down { Ic::Down } else { Ic::Up };
        icon(p, i, at, 14.0, t.rail_on);
        if d.failed > 0 || d.trouble {
            p.circle_filled(at + vec2(11.0, -10.0), 5.0, t.rail);
            // The strip is dark in every theme.
            p.circle_filled(at + vec2(11.0, -10.0), 4.0, Color32::from_rgb(0xff, 0xaa, 0x5c));
        }
        word(ui, b, &show::percent(d.done, d.all), t.rail_on);
        named(&q, "Transfers");
        egui::Popup::from_toggle_button_response(&q).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).align(egui::RectAlign::RIGHT_END).gap(8.0).show(|ui| {
            let (r, _) = ui.allocate_exact_size(vec2(268.0, 122.0 + 36.0), Sense::hover());
            self.progress(app, e, ui, Rect::from_min_size(r.min, vec2(r.width(), 122.0)), &d, true);
            let b = Rect::from_min_max(pos2(r.left() + 4.0, r.bottom() - 32.0), r.max - vec2(4.0, 2.0));
            if button_at(ui, &t, b, "Show all of them", Kind::Link, true).clicked() {
                self.acts.push(Act::Page(Page::Transfers));
                ui.close();
            }
        });
    }

    /// The column with the folders.
    pub(super) fn folders(&mut self, app: &mut App, e: &Arc<Engine>, ui: &mut Ui, r: Rect) {
        let t = app.t;
        let b = Rect::from_min_size(pos2(r.right() - 44.0, r.top() + 10.0), vec2(34.0, 34.0));
        self.search_field(ui, &t, Rect::from_min_max(r.min + vec2(10.0, 10.0), pos2(b.left() - 7.0, r.top() + 44.0)), "Search");
        let q = ui.interact(b, EId::unique("add"), Sense::click());
        named(&q, "Add");
        let h = ui.ctx().animate_bool_with_time(q.id, q.hovered() || q.has_focus(), 0.1);
        ui.painter().circle_filled(b.center(), 17.0, mix(t.button, Color32::WHITE, h * 0.10));
        icon(ui.painter(), Ic::Plus, b.center(), 19.0, Th::ON);
        if q.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        let mut a = None;
        egui::Popup::menu(&q).show(|ui| {
            for (i, name, x) in [(Ic::Clip, "Add files…", Act::AddFiles), (Ic::Pack, "Add a folder…", Act::AddFolder), (Ic::Plane, "From Telegram…", Act::FromTelegram), (Ic::Folder, "New folder", Act::NewFolder)] {
                if item(ui, &t, i, name) {
                    a = Some(x);
                }
            }
        });
        self.acts.extend(a);
        q.on_hover_text("Add files or a folder");

        // What moves is shown by the ring. Here is what has to be read.
        let foot = if self.doing(app, e).is_some_and(|d| d.trouble || d.left == 0) { self.strip(app, e, ui, r) } else { r.bottom() };
        let foot = self.update_card(app, e, ui, r.with_max_y(foot));
        self.tree.build(e, self.at.0);
        let mut tree = std::mem::take(&mut self.tree);
        let y = r.top() + 64.0;
        text(ui.painter(), pos2(r.left() + 18.0, y), Align2::LEFT_CENTER, "Folders", 12.0, W::M, t.sub, 100.0);
        if !tree.open.is_empty() && tree.lines.iter().any(|l| l.more == Some(true)) {
            let g = line_wide(ui, "Close all");
            let b = Rect::from_min_max(pos2(r.right() - 22.0 - g, y - 12.0), pos2(r.right() - 8.0, y + 12.0));
            let q = ui.interact(b, EId::unique("close all"), Sense::click());
            named(&q, "Close all");
            text(ui.painter(), pos2(b.right() - 7.0, y), Align2::RIGHT_CENTER, "Close all", 12.0, W::N, if q.hovered() || q.has_focus() { t.ink } else { t.link }, 100.0);
            if q.hovered() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            }
            if q.clicked() {
                tree.open.clear();
                tree.all.clear();
                tree.turn += 1;
            }
        }
        let area = Rect::from_min_max(pos2(r.left(), y + 14.0), pos2(r.right(), foot));
        let shelf = self.page == Page::Shelf && self.search.trim().is_empty();
        let mounted = app.shows_folder();
        let mut turn = None;
        let mut c = ui.new_child(egui::UiBuilder::new().max_rect(area));
        c.set_clip_rect(area.intersect(ui.clip_rect()));
        egui::ScrollArea::vertical().id_salt("folders").auto_shrink(false).show_rows(&mut c, LINE, tree.lines.len().max(1), |ui, range| {
            for k in range {
                let (whole, _) = ui.allocate_exact_size(vec2(r.width(), LINE), Sense::hover());
                let b = whole.shrink2(vec2(8.0, 0.5));
                let mid = b.center().y;
                let Some(l) = tree.lines.get(k) else {
                    text(ui.painter(), pos2(b.left() + 10.0, mid), Align2::LEFT_CENTER, "None yet", 13.0, W::N, t.sub, 160.0);
                    continue;
                };
                let id = l.item.id;
                let x = b.left() + 4.0 + l.deep.min(6) as f32 * 14.0;
                let q = ui.interact(b, EId::unique((if l.rest > 0 { "the rest" } else { "branch" }, id)), Sense::click());
                let h = ui.ctx().animate_bool_with_time(q.id, q.hovered() || q.has_focus(), 0.08);
                if q.hovered() {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                }
                if l.rest > 0 {
                    let s = format!("Show {} more", l.rest);
                    ui.painter().rect_filled(b, 8.0, t.ink.gamma_multiply(h * 0.06));
                    text(ui.painter(), pos2(x + 46.0, mid), Align2::LEFT_CENTER, &s, 12.5, W::N, t.link, b.right() - x - 50.0);
                    named(&q, &s);
                    if q.clicked() {
                        turn = Some((id, None));
                    }
                    continue;
                }
                let on = shelf && self.at.0 == id;
                // It's closed, and where we are is inside.
                let holds = shelf && !on && l.more == Some(false) && tree.path.contains(&id);
                let target = self.dragging.is_some() && ui.rect_contains_pointer(b);
                if target {
                    self.drop_on = Some(id);
                }
                let p = ui.painter();
                p.rect_filled(b, 8.0, if on { t.sel } else if holds { t.sel.gamma_multiply(0.35) } else { t.ink.gamma_multiply(h * 0.06) });
                if target {
                    p.rect_stroke(b, 8.0, Stroke::new(2.0, t.accent), StrokeKind::Inside);
                }
                let look = show::folder(&l.item);
                badge(p, pos2(x + 29.0, mid), 21.0, look.0, look.1);
                if self.is_synced(id) {
                    sync_mark(p, pos2(x + 29.0, mid), 21.0, if on { t.sel } else if t.dark { mix(t.side, t.rail, 0.5) } else { t.side });
                }
                let room = b.right() - x - 52.0;
                let g = text(p, pos2(x + 46.0, mid), Align2::LEFT_CENTER, &l.item.name, 13.0, if l.deep == 0 { W::M } else { W::N }, if on { Color32::WHITE } else { t.ink }, room);
                named(&q, &l.item.name);
                if q.clicked() {
                    self.acts.push(Act::Go(id));
                }
                self.folder_menu(e, &q, &t, &l.item, mounted);
                // It may be cut short.
                if g.width() > room - 18.0 {
                    q.on_hover_text(&l.item.name);
                }
                if let Some(open) = l.more {
                    let a = Rect::from_center_size(pos2(x + 8.0, mid), vec2(20.0, LINE - 2.0));
                    let q = ui.interact(a, EId::unique(("unfold", id)), Sense::click());
                    named(&q, if open { "Fold" } else { "Unfold" });
                    icon(ui.painter(), if open { Ic::Chevron } else { Ic::Next }, a.center(), 11.0, if on { Color32::WHITE } else if q.hovered() { t.ink } else { t.sub });
                    if q.clicked() {
                        turn = Some((id, Some(open)));
                    }
                }
            }
        });
        match turn {
            Some((id, None)) => {
                tree.all.insert(id);
                tree.turn += 1;
            }
            Some((id, Some(true))) => tree.fold(id),
            Some((id, Some(false))) => e.look(|ix| tree.unfold(ix, id)),
            None => {}
        }
        self.tree = tree;
    }

    /// Folders and files as cards.
    pub(super) fn cards(&mut self, app: &mut App, e: &Arc<Engine>, ui: &mut Ui, r: Rect) {
        let t = app.t;
        let pad = 18.0;
        let w = r.width() - 2.0 * pad;
        let fit = |least: f32| ((w + GAP) / (least + GAP)).floor().max(1.0) as usize;
        let zoom = app.set.tile;
        // The words below the picture stay as they are.
        let card = 50.0 + (CARD - 50.0) * zoom;
        let (nf, nt) = (fit(196.0), fit(148.0 * zoom));
        let wide = |n: usize| (w - GAP * (n - 1) as f32) / n as f32;
        let (wf, wt) = (wide(nf), wide(nt));
        let rows = std::mem::take(&mut self.rows);
        let lately = std::mem::take(&mut self.lately);
        // The folders are first.
        let dirs = rows.partition_point(|r| r.dir);
        let files = rows.len() - dirs;
        let shown = if self.page == Page::Shelf && self.search.trim().is_empty() && self.at.0 == Id::ROOT && dirs > 0 { lately.len().min(nt) } else { 0 };
        const HEAD: f32 = 34.0;
        let mut y = 14.0;
        let y_dirs = y;
        if dirs > 0 {
            y += dirs.div_ceil(nf) as f32 * (FOLDER + GAP);
        }
        let y_new = y;
        if shown > 0 {
            y += HEAD + card + GAP;
        }
        let y_head = y;
        // Without anything above them it's plain what they are.
        if files > 0 && y > 14.0 {
            y += HEAD;
        }
        let y_files = y;
        let total = y + files.div_ceil(nt) as f32 * (card + GAP) + 4.0;

        let mut c = ui.new_child(egui::UiBuilder::new().max_rect(r));
        c.set_clip_rect(r.intersect(ui.clip_rect()));
        let mut area = egui::ScrollArea::vertical().id_salt(("cards", self.at.0, format!("{:?}", self.page))).auto_shrink(false);
        if let Some(n) = self.scroll_to.take().and_then(|id| rows.iter().position(|r| r.id == id)) {
            let y = if n < dirs { y_dirs + (n / nf) as f32 * (FOLDER + GAP) } else { y_files + ((n - dirs) / nt) as f32 * (card + GAP) };
            area = area.vertical_scroll_offset((y - r.height() / 2.0 + card / 2.0).clamp(0.0, (total - r.height()).max(0.0)));
        }
        area.show_viewport(&mut c, |ui, vp| {
            ui.set_height(total);
            let o = ui.min_rect().min + vec2(pad, 0.0);
            let seen = |y: f32, h: f32| y + h >= vp.top() && y <= vp.bottom();
            let head = |ui: &Ui, y: f32, s: &str| text(ui.painter(), o + vec2(1.0, y + 14.0), Align2::LEFT_CENTER, s, 14.0, W::M, t.ink, 300.0);
            for (n, row) in rows[..dirs].iter().enumerate() {
                let y = y_dirs + (n / nf) as f32 * (FOLDER + GAP);
                if seen(y, FOLDER) {
                    self.folder_card(e, ui, &t, Rect::from_min_size(o + vec2((n % nf) as f32 * (wf + GAP), y), vec2(wf, FOLDER)), row);
                }
            }
            if shown > 0 && seen(y_new, HEAD + card) {
                head(ui, y_new, "Added lately");
                let label = "Show all";
                let bw = crate::app::widgets::wide(ui, label);
                if button_at(ui, &t, Rect::from_min_size(o + vec2(w - bw, y_new + 1.0), vec2(bw, 27.0)), label, Kind::Link, true).clicked() {
                    self.acts.push(Act::Page(Page::Recent));
                }
                let ids: Vec<Id> = lately[..shown].iter().map(|r| r.id).collect();
                for (n, (row, m)) in lately.iter().zip(e.marks(&ids)).enumerate() {
                    let b = Rect::from_min_size(o + vec2(n as f32 * (wt + GAP), y_new + HEAD), vec2(wt, card));
                    let q = ui.interact(b, EId::unique(("lately", row.id)), Sense::click());
                    self.card(app, e, ui, &t, b, row, m, &q);
                    named(&q, &row.name);
                    if q.clicked() && !q.double_clicked() {
                        self.acts.push(Act::Open(row.id));
                    }
                }
            }
            if y_files > y_head {
                head(ui, y_head, "Files");
            }
            let first = (((vp.top() - y_files) / (card + GAP)).floor().max(0.0) as usize * nt).min(files);
            let last = (((vp.bottom() - y_files) / (card + GAP)).ceil().max(0.0) as usize * nt).min(files).max(first);
            let part = &rows[dirs + first..dirs + last];
            let ids: Vec<Id> = part.iter().map(|r| r.id).collect();
            for (n, (row, m)) in part.iter().zip(e.marks(&ids)).enumerate() {
                let n = first + n;
                let b = Rect::from_min_size(o + vec2((n % nt) as f32 * (wt + GAP), y_files + (n / nt) as f32 * (card + GAP)), vec2(wt, card));
                let q = ui.interact(b, EId::unique(("row", row.id)), Sense::click_and_drag());
                self.card(app, e, ui, &t, b, row, m, &q);
                self.row_events(e, ui, &q, &t, row, m);
                if self.boxed(ui, b) {
                    self.pick_box(ui, &t, b.min + vec2(17.0, 17.0), row.id, &row.name, true);
                }
            }
        });
        self.rows = rows;
        self.lately = lately;
    }

    fn folder_card(&mut self, e: &Engine, ui: &mut Ui, t: &Th, b: Rect, d: &Row) {
        let q = ui.interact(b, EId::unique(("chip", d.id)), Sense::click_and_drag());
        let h = ui.ctx().animate_bool_with_time(q.id, over(ui, b) || q.has_focus(), 0.1);
        let on = self.sel.contains(&d.id);
        let boxed = self.boxed(ui, b);
        let target = self.dragging.as_ref().is_some_and(|l| !l.contains(&d.id)) && ui.rect_contains_pointer(b);
        if target {
            self.drop_on = Some(d.id);
        }
        let p = ui.painter();
        p.rect(b, 10.0, if on { t.pick() } else { mix(t.card(), t.ink, h * 0.04) }, Stroke::new(if target { 2.0 } else { 1.0 }, if on || target { t.accent } else { t.edge() }), StrokeKind::Inside);
        badge(p, pos2(b.left() + 31.0, b.center().y), 38.0, d.look.0, d.look.1);
        if self.is_synced(d.id) {
            sync_mark(p, pos2(b.left() + 31.0, b.center().y), 38.0, t.card());
        }
        let x = b.left() + 61.0;
        text(p, pos2(x, b.center().y - 9.0), Align2::LEFT_CENTER, &d.name, 13.0, W::M, t.ink, b.right() - x - if boxed { 32.0 } else { 10.0 });
        let s = if d.parts == 0 { "Empty".into() } else { format!("{}, {}", show::count(d.parts as usize, "file", "files"), show::size(d.size)) };
        text(p, pos2(x, b.center().y + 9.5), Align2::LEFT_CENTER, &s, 12.0, W::N, t.sub, b.right() - x - 10.0);
        self.row_events(e, ui, &q, t, d, Marks::default());
        if boxed {
            self.pick_box(ui, t, pos2(b.right() - 17.0, b.top() + 17.0), d.id, &d.name, false);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn card(&mut self, app: &App, e: &Arc<Engine>, ui: &Ui, t: &Th, b: Rect, row: &Row, m: Marks, q: &Response) {
        let on = self.sel.contains(&row.id);
        let h = ui.ctx().animate_bool_with_time(q.id, over(ui, b) || q.has_focus(), 0.1);
        let p = ui.painter();
        p.rect_filled(b, 10.0, if on { t.pick() } else { mix(t.card(), t.ink, h * 0.04) });
        let pic = Rect::from_min_max(b.min, pos2(b.right(), b.bottom() - 50.0));
        let round = CornerRadius { nw: 10, ne: 10, sw: 0, se: 0 };
        if row.is_media() || row.is_page() {
            self.tile(app, e, ui, t, pic, row, round, false);
        } else {
            p.rect_filled(pic, round, t.soft);
            self.file_disc(ui, t, pic.center(), 50.0, row);
        }
        let p = ui.painter();
        let x = b.left() + 11.0;
        let right = b.right() - 10.0;
        ticks(p, pos2(right, b.bottom() - 15.0), m.up, if m.up { t.link } else if m.failed { t.warn } else { t.sub });
        let mut edge = right - 22.0;
        if m.up {
            let (i, c, _) = whereabouts(m, t);
            let at = pos2(edge - 5.0, b.bottom() - 15.0);
            icon(p, i, at, 14.0, c);
            ui.interact(Rect::from_center_size(at, vec2(20.0, 22.0)), q.id.with("where"), Sense::hover()).on_hover_text(opens(m, row.size));
            edge -= 18.0;
        }
        if m.open {
            super::unlocked(ui, t, pos2(edge - 5.0, b.bottom() - 15.0), q);
            edge -= 18.0;
        }
        text(p, pos2(x, b.bottom() - 34.0), Align2::LEFT_CENTER, &row.name, 13.0, W::M, t.ink, right - x);
        let (s, how) = self.told(&Row { facts: Facts::default(), ..row.clone() }, m);
        text(p, pos2(x, b.bottom() - 15.0), Align2::LEFT_CENTER, &s, 12.0, W::N, [t.sub, t.link, t.warn][how as usize], edge - x);
        p.rect_stroke(b, 10.0, Stroke::new(if on { 2.0 } else { 1.0 }, if on { t.accent } else { t.edge() }), StrokeKind::Inside);
    }
}

/// How wide the column with the folders is, so that the files keep their room.
pub fn side(wish: f32, full: f32, info: bool) -> f32 {
    let rest = full - RAIL - 380.0 - if info && full >= 1000.0 { 252.0 } else { 0.0 };
    wish.min(rest).clamp(LEAST, 480.0)
}

/// The edge of that column can be moved. Twice on it brings back the usual width.
pub fn edge(app: &mut App, ui: &mut Ui, r: Rect) {
    let b = Rect::from_min_max(pos2(r.right() - 1.0, r.top()), pos2(r.right() + 6.0, r.bottom()));
    let q = ui.interact(b, EId::unique("edge of the folders"), Sense::click_and_drag());
    if q.hovered() || q.dragged() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
        ui.painter().vline(r.right(), r.y_range(), Stroke::new(2.0, app.t.accent.gamma_multiply(if q.dragged() { 1.0 } else { 0.6 })));
    }
    if q.dragged()
        && let Some(p) = q.interact_pointer_pos()
    {
        app.set.side = (p.x - r.left()).clamp(LEAST, 480.0);
    }
    if q.double_clicked() {
        app.set.side = SIDE;
    }
    if q.drag_stopped() || q.double_clicked() {
        app.save();
    }
}

fn line_wide(ui: &Ui, s: &str) -> f32 {
    crate::app::theme::line(ui.painter(), s, 12.0, W::N, Color32::WHITE, 200.0).size().x
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folders_leave_room_for_files() {
        assert_eq!(side(SIDE, 1180.0, true), SIDE);
        assert_eq!(side(480.0, 1180.0, false), 480.0);
        // However wide it was made, in a small window the files come first.
        assert_eq!(side(480.0, 640.0, true), 192.0);
        assert_eq!(side(480.0, 500.0, false), LEAST);
    }
}
