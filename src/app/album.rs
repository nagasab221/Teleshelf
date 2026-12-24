//! Photos and videos: favourites, albums, and going to a month.

use super::*;
use crate::model::Id;

/// What of the photos or videos is shown.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Part {
    #[default]
    All,
    Loved,
    Album(Id),
}

/// An album as it's needed here: its number of files, too.
pub(super) type Short = (Id, String, usize);

impl Files {
    /// Whether photos or videos from everywhere are shown.
    pub(super) fn is_media_page(&self) -> bool {
        matches!(self.page, Page::Only(Pile::Photos | Pile::Video)) && self.search.trim().is_empty()
    }
    pub(super) fn album(&self) -> Option<&Short> {
        match self.part {
            Part::Album(id) if self.is_media_page() => self.albums.1.iter().find(|a| a.0 == id),
            _ => None,
        }
    }

    pub(super) fn refresh_albums(&mut self, e: &Engine) {
        let now = e.changes();
        if self.albums.0 != now {
            self.albums = (now, e.albums().into_iter().map(|a| (a.id, a.name, a.files.len())).collect());
            if let Part::Album(id) = self.part
                && !self.albums.1.iter().any(|a| a.0 == id)
            {
                self.part = Part::All;
            }
        }
    }

    /// The bar with everything, the favourites and the albums. Returns how
    /// high it is.
    pub(super) fn parts(&mut self, ui: &mut Ui, body: Rect, t: &Th) -> f32 {
        let what = if self.page == Page::Only(Pile::Photos) { "All photos" } else { "All videos" };
        let mut all: Vec<(Option<Part>, Option<Ic>, String, String)> = vec![(Some(Part::All), None, what.into(), String::new()), (Some(Part::Loved), Some(Ic::Heart), "Favourites".into(), String::new())];
        all.extend(self.albums.1.iter().map(|a| (Some(Part::Album(a.0)), None, a.1.clone(), show::number(a.2))));
        all.push((None, Some(Ic::Plus), "New album".into(), String::new()));
        let mut at: Vec<Rect> = vec![];
        let (mut x, mut y) = (12.0, 8.0);
        for (_, i, name, n) in &all {
            let w = line(ui.painter(), name, 13.0, W::M, t.ink, 170.0).size().x + if n.is_empty() { 0.0 } else { line(ui.painter(), n, 12.0, W::N, t.sub, 60.0).size().x + 6.0 } + if i.is_some() { 46.0 } else { 28.0 };
            if x + w > body.width() - 12.0 && x > 12.0 {
                x = 12.0;
                y += 36.0;
            }
            at.push(Rect::from_min_size(pos2(x, y), vec2(w, 30.0)));
            x += w + 6.0;
        }
        let whole = y + 38.0;
        let r = Rect::from_min_size(body.min, vec2(body.width(), whole.min(116.0)));
        ui.painter().rect_filled(r, 0.0, t.strip);
        ui.painter().hline(r.x_range(), r.bottom(), Stroke::new(1.0, if t.dark { t.rail } else { t.line }));
        let mut c = ui.new_child(egui::UiBuilder::new().max_rect(r));
        c.set_clip_rect(r.intersect(ui.clip_rect()));
        egui::ScrollArea::vertical().id_salt("parts").auto_shrink(false).show_viewport(&mut c, |ui, _| {
            ui.set_height(whole);
            let o = ui.min_rect().min;
            for ((part, i, name, n), b) in all.iter().zip(&at) {
                let b = b.translate(o.to_vec2());
                if !b.intersects(ui.clip_rect()) {
                    continue;
                }
                let q = ui.interact(b, EId::unique(("part", name, format!("{part:?}"))), Sense::click());
                named(&q, name);
                let h = ui.ctx().animate_bool_with_time(q.id, q.hovered() || q.has_focus(), 0.1);
                let on = *part == Some(self.part);
                let p = ui.painter();
                p.rect_filled(b, 15.0, if on { t.button } else if part.is_none() { t.ink.gamma_multiply(h * 0.06) } else { mix(t.soft, t.ink, h * 0.06) });
                let ink = if on { Th::ON } else if part.is_none() { t.link } else { t.ink };
                let mut x = b.left() + 14.0;
                if let Some(i) = i {
                    icon(p, *i, pos2(x + 5.0, b.center().y), 15.0, ink);
                    x += 18.0;
                }
                let g = text(p, pos2(x, b.center().y), Align2::LEFT_CENTER, name, 13.0, W::M, ink, 170.0);
                text(p, pos2(g.right() + 6.0, b.center().y), Align2::LEFT_CENTER, n, 12.0, W::N, if on { Th::ON } else { t.sub }, 60.0);
                if q.hovered() {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                }
                // Photos can be dropped on an album.
                if let Some(Part::Album(id)) = part {
                    if self.dragging.is_some() && ui.rect_contains_pointer(b) {
                        self.drop_on = Some(*id);
                        ui.painter().rect_stroke(b, 15.0, Stroke::new(2.0, t.accent), StrokeKind::Inside);
                    }
                    let mut a = None;
                    q.context_menu(|ui| a = album_items(ui, t, *id, name));
                    self.acts.extend(a);
                }
                if q.clicked() {
                    match part {
                        Some(p) => {
                            self.part = *p;
                            self.sel.clear();
                        }
                        None => self.acts.push(Act::NewAlbum(vec![])),
                    }
                }
            }
        });
        r.height()
    }

    /// The buttons in the header of a page with pictures: months, and more.
    pub(super) fn wall_buttons(&mut self, ui: &mut Ui, t: &Th, mut place: impl FnMut(f32) -> Rect) {
        if self.is_media_page() {
            let q = icon_button(ui, t, place(34.0), Ic::Dots, "More", t.sub);
            let album = self.album().cloned();
            let mut a = None;
            egui::Popup::menu(&q).show(|ui| {
                if let Some((id, name, _)) = &album {
                    a = album_items(ui, t, *id, name);
                    gap(ui, t);
                }
                if item(ui, t, Ic::Plus, "New album…") {
                    a = Some(Act::NewAlbum(vec![]));
                }
                if item(ui, t, Ic::Copy, "Find duplicates") {
                    a = Some(Act::Twins);
                }
            });
            self.acts.extend(a);
        }
        // Which months there are, the newest year first.
        let mut years: Vec<(i32, [usize; 12])> = vec![];
        for r in self.rows.iter().filter(|r| r.is_media()) {
            let d = show::local(r.modified);
            let k = years.iter().position(|y| y.0 == d.year).unwrap_or_else(|| {
                years.push((d.year, [0; 12]));
                years.len() - 1
            });
            years[k].1[d.month as usize] += 1;
        }
        if years.iter().flat_map(|y| y.1).filter(|n| *n > 0).count() < 2 {
            return;
        }
        years.sort_by_key(|y| -y.0);
        let q = icon_button(ui, t, place(36.0), Ic::Month, "Go to a month", t.sub);
        egui::Popup::menu(&q).show(|ui| {
            const W1: f32 = 50.0;
            const H: f32 = 30.0;
            const YEAR: f32 = 30.0 + 3.0 * H + 6.0;
            let tall = (years.len() as f32 * YEAR).min(3.0 * YEAR).min(ui.ctx().content_rect().height() - 140.0);
            egui::ScrollArea::vertical().id_salt("months").max_height(tall).show(ui, |ui| {
                let (r, _) = ui.allocate_exact_size(vec2(4.0 * W1 + 8.0, years.len() as f32 * YEAR), Sense::hover());
                for (k, (year, months)) in years.iter().enumerate() {
                    let y = r.top() + k as f32 * YEAR;
                    text(ui.painter(), pos2(r.left() + 10.0, y + 15.0), Align2::LEFT_CENTER, &year.to_string(), 13.0, W::M, t.link, 100.0);
                    for (m, n) in months.iter().enumerate() {
                        let b = Rect::from_min_size(pos2(r.left() + (m % 4) as f32 * W1, y + 28.0 + (m / 4) as f32 * H), vec2(W1 - 2.0, H - 2.0));
                        let name = show::short_month(m as u8);
                        if *n == 0 {
                            text(ui.painter(), b.center(), Align2::CENTER_CENTER, name, 13.0, W::N, t.sub.gamma_multiply(0.45), W1);
                            continue;
                        }
                        let q = ui.interact(b, EId::unique(("month", *year, m)), Sense::click());
                        let label = show::long_month(*year, m as u8);
                        named(&q, &label);
                        if q.hovered() || q.has_focus() {
                            ui.painter().rect_filled(b, 7.0, t.ink.gamma_multiply(0.08));
                            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                        }
                        text(ui.painter(), b.center(), Align2::CENTER_CENTER, name, 13.0, W::M, t.ink, W1);
                        if q.clicked() {
                            self.jump = Some(label.clone());
                            ui.close();
                        }
                        q.on_hover_text(format!("{label}, {}", show::count(*n, "file", "files")));
                    }
                }
            });
        });
    }

    /// Does what albums and favourites are about.
    pub(super) fn act_album(&mut self, app: &mut App, e: &Engine, a: Act) {
        let media = |ids: Vec<Id>| -> Vec<Id> { e.look(|ix| ids.into_iter().filter(|i| ix.get(*i).is_some_and(|i| !i.is_dir() && matches!(media::kind(&i.name), Sort::Picture | Sort::Video))).collect()) };
        match a {
            Act::Love(ids, on) => {
                let l = media(ids);
                l.iter().for_each(|i| e.set_pinned(*i, on));
                app.say(match (on, l.len()) {
                    (true, 1) => "Added to the favourites".into(),
                    (true, n) => format!("Added {n} to the favourites"),
                    (false, _) => "No longer among the favourites".to_string(),
                });
            }
            Act::ToAlbum(ids) => {
                let l = media(ids);
                self.dialog = Some(if self.albums.1.is_empty() { Dialog::new_album(l) } else { Dialog::ToAlbum { ids: l } });
            }
            Act::NewAlbum(ids) => self.dialog = Some(Dialog::new_album(media(ids))),
            Act::AddTo(ids, album) => {
                let l = media(ids);
                e.add_to_album(album, &l);
                let name = self.albums.1.iter().find(|a| a.0 == album).map_or(String::new(), |a| a.1.clone());
                app.say(if l.len() == 1 { format!("Added to {name}") } else { format!("Added {} to {name}", l.len()) });
                self.sel.clear();
            }
            Act::TakeOut(ids, album) => {
                e.take_from_album(album, &ids);
                app.say("Taken out of the album. On the shelf, nothing changed.");
                self.sel.clear();
            }
            _ => {}
        }
    }
}

fn album_items(ui: &mut Ui, t: &Th, id: Id, name: &str) -> Option<Act> {
    let mut a = None;
    if item(ui, t, Ic::Pen, "Rename the album") {
        a = Some(Act::Rename(id));
    }
    if item_c(ui, t, Ic::Trash, "Delete the album", t.danger) {
        a = Some(Act::NoAlbum(id, name.into()));
    }
    a
}
