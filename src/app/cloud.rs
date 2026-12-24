//! The other look: places and a tree of folders on the left, files as cards.

use super::*;

pub const SIDE: f32 = 232.0;
const LINE: f32 = 33.0;
const GAP: f32 = 12.0;
const CARD: f32 = 160.0;
const FOLDER: f32 = 58.0;

/// The folders that are to be seen on the left.
#[derive(Default)]
pub struct Tree {
    key: Option<(u64, Id, usize)>,
    open: HashSet<Id>,
    lines: Vec<Branch>,
    /// The folders at the top, and the top itself.
    top: Vec<Id>,
}

struct Branch {
    item: Item,
    deep: usize,
    /// There are folders in it, and they're shown.
    more: Option<bool>,
}

impl Tree {
    fn build(&mut self, e: &Engine, at: Id) {
        let key = (e.changes(), at, self.open.len());
        if self.key == Some(key) {
            return;
        }
        e.look(|ix| {
            // Where we are can be seen.
            if self.key.is_none_or(|k| k.1 != at) {
                let c = ix.chain(at);
                self.open.extend(c.iter().take(c.len().saturating_sub(1)).map(|i| i.id));
            }
            let dirs = |of: Id| {
                let mut l: Vec<Item> = ix.children(of).filter(|i| i.is_dir() && !hidden(i)).cloned().collect();
                l.sort_by(|a, b| b.pinned.cmp(&a.pinned).then_with(|| natural(&a.name, &b.name)));
                l
            };
            self.lines.clear();
            let mut rest: Vec<(Item, usize)> = dirs(Id::ROOT).into_iter().rev().map(|i| (i, 0)).collect();
            self.top = rest.iter().map(|i| i.0.id).chain([Id::ROOT]).collect();
            while let Some((i, deep)) = rest.pop() {
                let more = ix.children(i.id).any(|c| c.is_dir()).then(|| self.open.contains(&i.id));
                if more == Some(true) {
                    rest.extend(dirs(i.id).into_iter().rev().map(|c| (c, deep + 1)));
                }
                self.lines.push(Branch { item: i, deep, more });
            }
        });
        self.key = Some((key.0, at, self.open.len()));
    }
}

impl Files {
    /// What this look calls the place outside all folders.
    pub(super) fn top_name(&self) -> &'static str {
        if self.cloud { "All files" } else { "Quick drop" }
    }

    pub(super) fn total(&self) -> Sum {
        let s = self.sums.lock().clone();
        self.tree.top.iter().filter_map(|i| s.of.get(i)).fold(Sum::default(), |a, s| Sum { files: a.files + s.files, size: a.size + s.size, ..a })
    }

    /// The left part.
    pub(super) fn places(&mut self, app: &mut App, e: &Arc<Engine>, ui: &mut Ui, r: Rect) {
        let t = app.t;
        if icon_button(ui, &t, Rect::from_min_size(r.min + vec2(8.0, 10.0), vec2(34.0, 34.0)), Ic::Menu, "Menu", t.sub).clicked() {
            self.drawer = true;
        }
        self.search_field(ui, &t, Rect::from_min_max(r.min + vec2(48.0, 10.0), pos2(r.right() - 10.0, r.top() + 44.0)), "Search");

        let b = Rect::from_min_size(r.min + vec2(10.0, 54.0), vec2(r.width() - 20.0, 38.0));
        let q = ui.interact(b, EId::unique("add"), Sense::click());
        named(&q, "Add");
        let h = ui.ctx().animate_bool_with_time(q.id, q.hovered() || q.has_focus(), 0.1);
        ui.painter().rect_filled(b, 19.0, mix(t.button, Color32::WHITE, h * 0.10));
        let g = text(ui.painter(), b.center() + vec2(12.0, 0.0), Align2::CENTER_CENTER, "Add", 14.0, W::M, Th::ON, 100.0);
        icon(ui.painter(), Ic::Plus, pos2(g.left() - 15.0, b.center().y), 19.0, Th::ON);
        if q.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        let mut a = None;
        egui::Popup::menu(&q).show(|ui| {
            for (i, name, x) in [(Ic::Clip, "Add files…", Act::AddFiles), (Ic::Pack, "Add a folder…", Act::AddFolder), (Ic::Folder, "New folder", Act::NewFolder)] {
                if item(ui, &t, i, name) {
                    a = Some(x);
                }
            }
        });
        self.acts.extend(a);

        let foot = self.strip(app, e, ui, r);
        let area = Rect::from_min_max(pos2(r.left(), b.bottom() + 8.0), pos2(r.right(), foot));
        self.tree.build(e, self.at.0);
        let tree = std::mem::take(&mut self.tree);
        let shelf = self.page == Page::Shelf && self.search.trim().is_empty();
        let mounted = app.shelf.as_ref().is_some_and(|s| s.mount.is_some());
        const PLACES: [(&str, Ic, Page); 8] = [("All files", Ic::Home, Page::Shelf), ("Recent", Ic::Clock, Page::Recent), ("Photos", Ic::Photo, Page::Only(Pile::Photos)), ("Videos", Ic::Film, Page::Only(Pile::Video)), ("Documents", Ic::Doc, Page::Only(Pile::Docs)), ("Music", Ic::Music, Page::Only(Pile::Music)), ("Trash", Ic::Trash, Page::Trash), ("Settings", Ic::Gear, Page::Prefs)];
        let mut turn = None;
        let mut c = ui.new_child(egui::UiBuilder::new().max_rect(area));
        c.set_clip_rect(area.intersect(ui.clip_rect()));
        egui::ScrollArea::vertical().id_salt("places").auto_shrink(false).show_rows(&mut c, LINE, PLACES.len() + 1 + tree.lines.len().max(1), |ui, range| {
            for k in range {
                let (whole, _) = ui.allocate_exact_size(vec2(r.width(), LINE), Sense::hover());
                let b = whole.shrink2(vec2(8.0, 0.5));
                if k == PLACES.len() {
                    text(ui.painter(), pos2(b.left() + 10.0, b.center().y + 4.0), Align2::LEFT_CENTER, "Folders", 12.0, W::M, t.sub, 120.0);
                    continue;
                }
                if k > PLACES.len() && tree.lines.is_empty() {
                    text(ui.painter(), pos2(b.left() + 10.0, b.center().y), Align2::LEFT_CENTER, "None yet", 13.0, W::N, t.sub, 160.0);
                    continue;
                }
                let line = k.checked_sub(PLACES.len() + 1).map(|n| &tree.lines[n]);
                let key = line.map_or(EId::unique(("place", k)), |l| EId::unique(("branch", l.item.id)));
                let q = ui.interact(b, key, Sense::click());
                let on = match line {
                    Some(l) => shelf && self.at.0 == l.item.id,
                    None if k == 0 => shelf && self.at.0 == Id::ROOT,
                    None => self.page == PLACES[k].2,
                };
                let to = line.map(|l| l.item.id).or((k == 0).then_some(Id::ROOT));
                let target = self.dragging.is_some() && to.is_some() && ui.rect_contains_pointer(b);
                if target {
                    self.drop_on = to;
                }
                let h = ui.ctx().animate_bool_with_time(q.id, q.hovered() || q.has_focus(), 0.08);
                let p = ui.painter();
                p.rect_filled(b, 8.0, if on { t.sel } else { t.ink.gamma_multiply(h * 0.06) });
                if target {
                    p.rect_stroke(b, 8.0, Stroke::new(2.0, t.accent), StrokeKind::Inside);
                }
                if q.hovered() {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                }
                let ink = if on { Color32::WHITE } else { t.ink };
                let mid = b.center().y;
                let Some(l) = line else {
                    let (name, i, page) = PLACES[k];
                    icon(p, i, pos2(b.left() + 20.0, mid), 19.0, if on { Color32::WHITE } else { t.sub });
                    text(p, pos2(b.left() + 41.0, mid), Align2::LEFT_CENTER, name, 13.0, W::M, ink, b.width() - 50.0);
                    named(&q, name);
                    if q.clicked() {
                        self.acts.push(if k == 0 { Act::Go(Id::ROOT) } else { Act::Page(page) });
                    }
                    continue;
                };
                let x = b.left() + 4.0 + l.deep.min(6) as f32 * 14.0;
                let look = show::folder(&l.item);
                badge(p, pos2(x + 29.0, mid), 22.0, look.0, look.1);
                text(p, pos2(x + 46.0, mid), Align2::LEFT_CENTER, &l.item.name, 13.0, W::M, ink, b.right() - x - 54.0);
                named(&q, &l.item.name);
                if q.clicked() {
                    self.acts.push(Act::Go(l.item.id));
                }
                self.folder_menu(&q, &t, &l.item, mounted);
                if let Some(open) = l.more {
                    let a = Rect::from_center_size(pos2(x + 9.0, mid), vec2(18.0, LINE - 2.0));
                    let q = ui.interact(a, EId::unique(("unfold", l.item.id)), Sense::click());
                    named(&q, if open { "Fold" } else { "Unfold" });
                    icon(ui.painter(), if open { Ic::Chevron } else { Ic::Next }, a.center(), 11.0, if on { Color32::WHITE } else if q.hovered() { t.ink } else { t.sub });
                    if q.clicked() {
                        turn = Some((l.item.id, open));
                    }
                }
            }
        });
        self.tree = tree;
        if let Some((id, open)) = turn {
            if open { self.tree.open.remove(&id) } else { self.tree.open.insert(id) };
        }
    }

    /// Folders and files as cards.
    pub(super) fn cards(&mut self, app: &mut App, e: &Arc<Engine>, ui: &mut Ui, r: Rect) {
        let t = app.t;
        let pad = 18.0;
        let w = r.width() - 2.0 * pad;
        let fit = |least: f32| ((w + GAP) / (least + GAP)).floor().max(1.0) as usize;
        let (nf, nt) = (fit(196.0), fit(148.0));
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
            y += HEAD + CARD + GAP;
        }
        let y_head = y;
        // Without anything above them it's plain what they are.
        if files > 0 && y > 14.0 {
            y += HEAD;
        }
        let y_files = y;
        let total = y + files.div_ceil(nt) as f32 * (CARD + GAP) + 4.0;

        let mut c = ui.new_child(egui::UiBuilder::new().max_rect(r));
        c.set_clip_rect(r.intersect(ui.clip_rect()));
        let mut area = egui::ScrollArea::vertical().id_salt(("cards", self.at.0, format!("{:?}", self.page))).auto_shrink(false);
        if let Some(n) = self.scroll_to.take().and_then(|id| rows.iter().position(|r| r.id == id)) {
            let y = if n < dirs { y_dirs + (n / nf) as f32 * (FOLDER + GAP) } else { y_files + ((n - dirs) / nt) as f32 * (CARD + GAP) };
            area = area.vertical_scroll_offset((y - r.height() / 2.0 + CARD / 2.0).clamp(0.0, (total - r.height()).max(0.0)));
        }
        area.show_viewport(&mut c, |ui, vp| {
            ui.set_height(total);
            let o = ui.min_rect().min + vec2(pad, 0.0);
            let seen = |y: f32, h: f32| y + h >= vp.top() && y <= vp.bottom();
            let head = |ui: &Ui, y: f32, s: &str| text(ui.painter(), o + vec2(1.0, y + 14.0), Align2::LEFT_CENTER, s, 14.0, W::M, t.ink, 300.0);
            for (n, row) in rows[..dirs].iter().enumerate() {
                let y = y_dirs + (n / nf) as f32 * (FOLDER + GAP);
                if seen(y, FOLDER) {
                    self.folder_card(ui, &t, Rect::from_min_size(o + vec2((n % nf) as f32 * (wf + GAP), y), vec2(wf, FOLDER)), row);
                }
            }
            if shown > 0 && seen(y_new, HEAD + CARD) {
                head(ui, y_new, "Added lately");
                let label = "Show all";
                let bw = crate::app::widgets::wide(ui, label);
                if button_at(ui, &t, Rect::from_min_size(o + vec2(w - bw, y_new + 1.0), vec2(bw, 27.0)), label, Kind::Link, true).clicked() {
                    self.acts.push(Act::Page(Page::Recent));
                }
                let ids: Vec<Id> = lately[..shown].iter().map(|r| r.id).collect();
                for (n, (row, m)) in lately.iter().zip(e.marks(&ids)).enumerate() {
                    let b = Rect::from_min_size(o + vec2(n as f32 * (wt + GAP), y_new + HEAD), vec2(wt, CARD));
                    let q = ui.interact(b, EId::unique(("lately", row.id)), Sense::click());
                    self.card(app, e, ui, &t, b, row, m, &q);
                    named(&q, &row.name);
                    if q.clicked() {
                        self.acts.push(Act::Open(row.id));
                    }
                }
            }
            if y_files > y_head {
                head(ui, y_head, "Files");
            }
            let first = (((vp.top() - y_files) / (CARD + GAP)).floor().max(0.0) as usize * nt).min(files);
            let last = (((vp.bottom() - y_files) / (CARD + GAP)).ceil().max(0.0) as usize * nt).min(files).max(first);
            let part = &rows[dirs + first..dirs + last];
            let ids: Vec<Id> = part.iter().map(|r| r.id).collect();
            for (n, (row, m)) in part.iter().zip(e.marks(&ids)).enumerate() {
                let n = first + n;
                let b = Rect::from_min_size(o + vec2((n % nt) as f32 * (wt + GAP), y_files + (n / nt) as f32 * (CARD + GAP)), vec2(wt, CARD));
                let q = ui.interact(b, EId::unique(("row", row.id)), Sense::click_and_drag());
                self.card(app, e, ui, &t, b, row, m, &q);
                self.row_events(ui, &q, &t, row, m);
            }
        });
        self.rows = rows;
        self.lately = lately;
    }

    fn folder_card(&mut self, ui: &mut Ui, t: &Th, b: Rect, d: &Row) {
        let q = ui.interact(b, EId::unique(("chip", d.id)), Sense::click_and_drag());
        let h = ui.ctx().animate_bool_with_time(q.id, q.hovered() || q.has_focus(), 0.1);
        let on = self.sel.contains(&d.id);
        let target = self.dragging.as_ref().is_some_and(|l| !l.contains(&d.id)) && ui.rect_contains_pointer(b);
        if target {
            self.drop_on = Some(d.id);
        }
        let p = ui.painter();
        p.rect(b, 10.0, if on { t.pick() } else { mix(t.card(), t.ink, h * 0.04) }, Stroke::new(if target { 2.0 } else { 1.0 }, if on || target { t.accent } else { t.edge() }), StrokeKind::Inside);
        badge(p, pos2(b.left() + 31.0, b.center().y), 38.0, d.look.0, d.look.1);
        let x = b.left() + 61.0;
        text(p, pos2(x, b.center().y - 9.0), Align2::LEFT_CENTER, &d.name, 13.0, W::M, t.ink, b.right() - x - 10.0);
        let s = if d.parts == 0 { "Empty".into() } else { format!("{}, {}", show::count(d.parts as usize, "file", "files"), show::size(d.size)) };
        text(p, pos2(x, b.center().y + 9.5), Align2::LEFT_CENTER, &s, 12.0, W::N, t.sub, b.right() - x - 10.0);
        if q.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        named(&q, &d.name);
        if q.clicked() {
            let m = ui.input(|i| i.modifiers);
            self.acts.push(if m.command || m.shift { Act::Select(d.id, m) } else { Act::Go(d.id) });
        }
        self.row_drag(&q, d.id);
        self.menu(&q, t, d, Marks::default());
    }

    #[allow(clippy::too_many_arguments)]
    fn card(&mut self, app: &App, e: &Arc<Engine>, ui: &Ui, t: &Th, b: Rect, row: &Row, m: Marks, q: &Response) {
        let on = self.sel.contains(&row.id);
        let h = ui.ctx().animate_bool_with_time(q.id, q.hovered() || q.has_focus(), 0.1);
        let p = ui.painter();
        p.rect_filled(b, 10.0, if on { t.pick() } else { mix(t.card(), t.ink, h * 0.04) });
        let pic = Rect::from_min_max(b.min, pos2(b.right(), b.bottom() - 50.0));
        let round = CornerRadius { nw: 10, ne: 10, sw: 0, se: 0 };
        if row.is_media() {
            self.tile(app, e, ui, t, pic, row, round, false);
        } else {
            p.rect_filled(pic, round, t.soft);
            self.file_disc(ui, t, pic.center(), 50.0, row, false);
        }
        let p = ui.painter();
        let x = b.left() + 11.0;
        let right = b.right() - 10.0;
        ticks(p, pos2(right, b.bottom() - 15.0), m.up, if m.up { t.link } else if m.failed { t.warn } else { t.sub });
        let mut edge = right - 22.0;
        if m.up && (m.keep || m.here) {
            icon(p, Ic::Screen, pos2(edge - 5.0, b.bottom() - 15.0), 13.0, if m.keep { t.link } else { t.sub });
            edge -= 18.0;
        }
        text(p, pos2(x, b.bottom() - 34.0), Align2::LEFT_CENTER, &row.name, 13.0, W::M, t.ink, right - x);
        let (s, how) = self.told(&Row { facts: Facts::default(), ..row.clone() }, m);
        text(p, pos2(x, b.bottom() - 15.0), Align2::LEFT_CENTER, &s, 12.0, W::N, [t.sub, t.link, t.warn][how as usize], edge - x);
        p.rect_stroke(b, 10.0, Stroke::new(if on { 2.0 } else { 1.0 }, if on { t.accent } else { t.edge() }), StrokeKind::Inside);
    }
}
