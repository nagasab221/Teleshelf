//! Looking at pictures, over the whole window.

use super::files::{Act, heart, play};
use super::film::Film;
use super::pictures::{Pictures, unpack};
use super::theme::*;
use super::widgets::*;
use super::{App, Msg, show};
use crate::crypto::BLOCK_PLAIN;
use crate::engine::Engine;
use crate::media::{Kind as Sort, kind};
use crate::model::Id;
use eframe::egui::{self, Align2, Color32, Id as EId, Key, Modifiers, Rect, Sense, TextureHandle, TextureOptions, Ui, Vec2, pos2, vec2};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::time::{Duration, Instant};

pub struct Viewer {
    ids: Vec<Id>,
    at: usize,
    full: Vec<(Id, Option<TextureHandle>)>,
    asked: Vec<Load>,
    zoom: f32,
    since: Instant,
    off: Vec2,
    film: Option<Film>,
    /// Films begin by themselves once they're opened.
    start: bool,
    /// The small version of it is playing.
    small: bool,
    /// Which of the two is wanted, once it was said.
    want_small: Option<bool>,
    /// The window fills the screen because of the film.
    wide: bool,
    /// Turned to the right this many times. Only on the screen.
    turned: usize,
    /// Something's in front of it that the keys are for.
    pub quiet: bool,
}

/// A picture on its way. It stops when nobody waits for it any more, so that
/// the whole line is there for the one that's looked at.
struct Load {
    id: Id,
    size: u64,
    got: Arc<AtomicU64>,
    /// How many pieces at a time.
    wide: Arc<AtomicU64>,
    task: tokio::task::AbortHandle,
}

impl Drop for Load {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// The largest side a picture is shown with.
const MOST: u32 = 4096;

impl Viewer {
    pub fn new(ids: Vec<Id>, id: Id) -> Viewer {
        let at = ids.iter().position(|i| *i == id).unwrap_or(0);
        Viewer { ids, at, full: vec![], asked: vec![], zoom: 1.0, off: Vec2::ZERO, since: Instant::now(), film: None, start: true, wide: false, small: false, want_small: None, turned: 0, quiet: false }
    }

    pub fn got(&mut self, ctx: &egui::Context, id: Id, img: Option<egui::ColorImage>) {
        self.asked.retain(|a| a.id != id);
        let tex = img.map(|i| ctx.load_texture("picture", i, TextureOptions::LINEAR));
        self.full.push((id, tex));
        // A few are kept, for going back and forth.
        if self.full.len() > 5 {
            self.full.remove(0);
        }
    }

    fn asks(&self, id: Id) -> bool {
        self.asked.iter().any(|a| a.id == id)
    }

    /// What's asked for arrives even if it's no longer wanted, so only few
    /// pieces are at once, and fewer for a picture that's only next in line.
    fn ask(&mut self, app: &App, e: &Arc<Engine>, id: Id, wide: u64) {
        if let Some(a) = self.asked.iter().find(|a| a.id == id) {
            a.wide.store(wide, Relaxed);
        }
        if self.asks(id) || self.full.iter().any(|f| f.0 == id) {
            return;
        }
        let Some((name, size)) = e.look(|ix| ix.get(id).map(|i| i.name.clone())).map(|n| (n, e.size(id))) else { return };
        if kind(&name) != Sort::Picture || size > 300 << 20 {
            return;
        }
        let (got, wide) = (Arc::new(AtomicU64::new(0)), Arc::new(AtomicU64::new(wide)));
        let (e, post, sum, most) = (e.clone(), app.post.clone(), got.clone(), wide.clone());
        let task = app.rt.spawn(async move {
            // Piece by piece, to tell how far it is.
            let piece = BLOCK_PLAIN as u64;
            let mut set = tokio::task::JoinSet::new();
            let mut left = (0..size).step_by(BLOCK_PLAIN);
            let mut b = vec![0; size as usize];
            loop {
                while (set.len() as u64) < most.load(Relaxed)
                    && let Some(at) = left.next()
                {
                    let e = e.clone();
                    set.spawn(async move { (at, e.read(id, at, piece as usize, Duration::from_secs(60)).await) });
                }
                let Some(r) = set.join_next().await else { break };
                match r {
                    Ok((at, Ok(p))) if p.len() as u64 == piece.min(size - at) => {
                        b[at as usize..at as usize + p.len()].copy_from_slice(&p);
                        sum.fetch_add(p.len() as u64, Relaxed);
                    }
                    _ => return post.send(Msg::Viewed(id, None)),
                }
            }
            let img = tokio::task::spawn_blocking(move || unpack(&b, MOST).or_else(|| other(&b, MOST))).await.ok().flatten();
            post.send(Msg::Viewed(id, img));
        });
        self.asked.push(Load { id, size, got, wide, task: task.abort_handle() });
    }

    fn turn(&mut self, by: i64) {
        self.at = (self.at as i64 + by).clamp(0, self.ids.len() as i64 - 1) as usize;
        self.turned = 0;
        // One film after another.
        self.start = self.film.take().is_some();
        self.want_small = None;
        self.zoom = 1.0;
        self.off = Vec2::ZERO;
    }

    pub fn playing(&self) -> bool {
        self.film.as_ref().is_some_and(Film::playing)
    }
    #[cfg(debug_assertions)]
    pub fn says(&self) -> String {
        self.film.as_ref().map(Film::says).unwrap_or_default()
    }

    /// False if it can't be done here.
    fn play(&mut self, app: &mut App, e: &Arc<Engine>, ui: &Ui, id: Id, at: Option<f64>) -> bool {
        self.film = None;
        // The small one loads in time on any line, so it's first, unless
        // the original needn't be loaded.
        let (have, size) = e.here(id);
        let small = e.small_of(id).filter(|_| self.want_small.unwrap_or(have < size));
        self.small = small.is_some();
        match Film::new(app, e, ui.ctx(), id, small.unwrap_or(id), at) {
            Ok(f) => {
                self.film = Some(f);
                true
            }
            Err(why) => {
                app.say(why);
                false
            }
        }
    }

    /// Fills the screen, or no longer.
    fn widen(&mut self, ctx: &egui::Context, on: bool) {
        if self.wide != on {
            self.wide = on;
            ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(on));
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn film(&mut self, app: &mut App, e: &Arc<Engine>, ui: &mut Ui, full: Rect, id: Id, name: &str, pics: &mut Pictures, acts: &mut Vec<Act>) -> bool {
        let t = DARK;
        // The window's own bar goes, too.
        let full = if self.wide { ui.ctx().content_rect() } else { full };
        ui.set_clip_rect(full);
        let bg = ui.interact(full, EId::unique("viewer bg"), Sense::click());
        ui.painter().rect_filled(full, 0.0, Color32::BLACK);
        let mut film = self.film.take().expect("seen just before");
        let still = e.content(id).and_then(|c| pics.get(e, &app.rt, ui.ctx(), id, c.sid));
        film.quiet = self.quiet;
        film.picture(app, ui, full, still.as_ref());
        let mut stay = true;
        if let Some(why) = film.problem() {
            let c = full.center();
            icon(ui.painter(), Ic::Warn, c - vec2(0.0, 60.0), 38.0, t.warn);
            let g = para(ui.painter(), pos2(-9000.0, -9000.0), &why, 13.5, W::N, t.ink, 460.0);
            para(ui.painter(), pos2(c.x - g.width() / 2.0, c.y - 26.0), &why, 13.5, W::N, t.ink, 460.0);
            let w = wide(ui, "Open with another program");
            if button_at(ui, &t, Rect::from_center_size(c + vec2(0.0, 48.0), vec2(w, 34.0)), "Open with another program", Kind::Main, true).clicked() {
                acts.push(Act::Outside(id));
                stay = false;
            }
        }
        let two = e.small_of(id).is_some();
        let (wide, other) = film.controls(app, e, ui, &t, full, &bg, two.then_some(("Original", !self.small)));
        let at = film.at();
        let shown = film.shown;
        self.film = Some(film);
        if other {
            self.want_small = Some(!self.small);
            self.play(app, e, ui, id, Some(at));
            return true;
        }
        if wide {
            let on = !self.wide;
            self.widen(ui.ctx(), on);
        }
        if shown > 0.0 {
            let mut ui = ui.new_child(egui::UiBuilder::new().max_rect(full));
            ui.multiply_opacity(shown);
            let ui = &mut ui;
            fade(ui.painter(), Rect::from_min_size(full.min, vec2(full.width(), 60.0)), Color32::from_black_alpha(190), Color32::TRANSPARENT);
            let at = |n: f32| Rect::from_min_size(pos2(full.right() - 8.0 - 38.0 * n, full.top() + 9.0), vec2(36.0, 36.0));
            if icon_button(ui, &t, at(1.0), Ic::Close, "Close", Color32::WHITE).clicked() {
                stay = false;
            }
            if icon_button(ui, &t, at(2.0), Ic::Down, "Save a copy", Color32::WHITE).clicked() {
                acts.push(Act::Copy(vec![id]));
            }
            if icon_button(ui, &t, at(3.0), Ic::Eye, "Open with another program", Color32::WHITE).clicked() {
                acts.push(Act::Outside(id));
                stay = false;
            }
            if self.love(e, ui, at(4.0), id) {
                acts.push(Act::Love(vec![id], !loved(e, id)));
            }
            text(ui.painter(), pos2(full.left() + 18.0, full.top() + 27.0), Align2::LEFT_CENTER, name, 14.0, W::M, Color32::WHITE, full.width() - 200.0);
            for (by, i, tip, x, on) in [(-1, Ic::Prev, "Previous", full.left() + 34.0, self.at > 0), (1, Ic::Next, "Next", full.right() - 34.0, self.at + 1 < self.ids.len())] {
                let b = Rect::from_center_size(pos2(x, full.center().y), vec2(44.0, 44.0));
                if on {
                    ui.painter().circle_filled(b.center(), 21.0, Color32::from_black_alpha(120));
                    if icon_button(ui, &t, b, i, tip, Color32::WHITE).clicked() {
                        self.turn(by);
                    }
                }
            }
        }
        if !self.menu(app, e, ui, &bg, id, name, true, acts) {
            stay = false;
        }
        if !self.quiet && ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape)) {
            if self.wide { self.widen(ui.ctx(), false) } else { stay = false }
        }
        if !stay {
            self.widen(ui.ctx(), false);
        }
        stay
    }

    /// The menu, and the keys that do the same. False if there's nothing left
    /// to look at.
    #[allow(clippy::too_many_arguments)]
    fn menu(&mut self, app: &App, e: &Engine, ui: &Ui, bg: &egui::Response, id: Id, name: &str, video: bool, acts: &mut Vec<Act>) -> bool {
        let t = app.t;
        let (mut delete, mut stay, mut turn) = (false, true, false);
        let plain = !video && !name.to_lowercase().ends_with(".svg");
        bg.context_menu(|ui| {
            if plain && item(ui, &t, Ic::Copy, "Copy picture") {
                acts.push(Act::ClipPicture(id));
            }
            if video && item(ui, &t, Ic::Copy, "Copy file") {
                acts.push(Act::Clip(vec![id]));
            }
            if item(ui, &t, Ic::Down, "Save a copy…") {
                acts.push(Act::Copy(vec![id]));
            }
            if item(ui, &t, Ic::Eye, "Open in another program") {
                acts.push(Act::Outside(id));
            }
            if plain && item(ui, &t, Ic::Screen, "Set as wallpaper") {
                acts.push(Act::Wallpaper(id));
            }
            gap(ui, &t);
            let on = loved(e, id);
            if item(ui, &t, Ic::Heart, if on { "Remove from favourites" } else { "Add to favourites" }) {
                acts.push(Act::Love(vec![id], !on));
            }
            if item(ui, &t, Ic::Photo, "Add to album…") {
                acts.push(Act::ToAlbum(vec![id]));
            }
            if item(ui, &t, Ic::Folder, "Go to its folder") {
                acts.push(Act::Find(id));
                stay = false;
            }
            if !video {
                turn = item(ui, &t, Ic::Retry, "Turn it on the screen");
            }
            gap(ui, &t);
            delete = item_c(ui, &t, Ic::Trash, "Delete", t.danger);
        });
        if !self.quiet {
            delete |= ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Delete));
            turn |= !video && ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::R));
            let copy = ui.input_mut(|i| {
                let n = i.events.len();
                i.events.retain(|e| !matches!(e, egui::Event::Copy));
                i.events.len() < n
            });
            if copy {
                acts.push(if plain { Act::ClipPicture(id) } else { Act::Clip(vec![id]) });
            }
            // The mouse's "back" goes back to the files.
            stay &= !ui.input(|i| i.pointer.button_pressed(egui::PointerButton::Extra1));
        }
        if turn {
            self.turned = (self.turned + 1) % 4;
            (self.zoom, self.off) = (1.0, Vec2::ZERO);
        }
        if delete {
            acts.push(Act::Trash(vec![id]));
            self.ids.retain(|i| *i != id);
            if self.ids.is_empty() {
                self.film = None;
                return false;
            }
            // The next one takes its place.
            self.turn(0);
            self.start = false;
        }
        stay
    }

    /// The heart. True when it's clicked.
    fn love(&self, e: &Engine, ui: &mut Ui, r: Rect, id: Id) -> bool {
        let on = loved(e, id);
        let q = icon_button(ui, &DARK, r, Ic::Heart, if on { "Remove from favourites" } else { "Add to favourites" }, if on { Color32::TRANSPARENT } else { Color32::WHITE });
        if on {
            heart(ui.painter(), r.center(), 20.0, true, Color32::from_rgb(0xff, 0x6b, 0x7d));
        }
        q.clicked()
    }

    /// Whether it stays open.
    pub fn draw(&mut self, app: &mut App, e: &Arc<Engine>, ui: &mut Ui, full: Rect, pics: &mut Pictures, acts: &mut Vec<Act>) -> bool {
        let mut stay = true;
        egui::Area::new(EId::unique("viewer")).order(egui::Order::Foreground).fixed_pos(full.min).show(ui.ctx(), |ui| {
            // It's as large as the window, or the wheel goes to what's behind.
            ui.expand_to_include_rect(full);
            stay = self.inside(app, e, ui, full, pics, acts);
        });
        stay
    }

    fn inside(&mut self, app: &mut App, e: &Arc<Engine>, ui: &mut Ui, full: Rect, pics: &mut Pictures, acts: &mut Vec<Act>) -> bool {
        let t = DARK;
        let id = self.ids[self.at];
        let Some((item, c)) = e.look(|ix| ix.get(id).cloned()).and_then(|i| Some((i, e.content(id)?))) else { return false };
        let video = kind(&item.name) == Sort::Video;
        if video && std::mem::take(&mut self.start) && !self.play(app, e, ui, id, None) {
            acts.push(Act::Outside(id));
            return false;
        }
        if self.film.is_some() {
            return self.film(app, e, ui, full, id, &item.name, pics, acts);
        }
        if !self.full.iter().any(|f| f.0 == id) {
            self.asked.retain(|a| a.id == id);
        }
        self.ask(app, e, id, 5);
        // The next ones, before they're wanted.
        for n in [self.at + 1, self.at.wrapping_sub(1)] {
            if let Some(i) = self.ids.get(n).copied()
                && !self.asks(id)
            {
                self.ask(app, e, i, 2);
            }
        }

        let bg = ui.interact(full, EId::unique("viewer bg"), Sense::click_and_drag());
        ui.painter().rect_filled(full, 0.0, Color32::from_rgb(10, 14, 18));
        let room = Rect::from_min_max(full.min + vec2(0.0, 54.0), full.max - vec2(0.0, 12.0));
        let big = self.full.iter().find(|f| f.0 == id).map(|f| f.1.clone());
        let small = pics.get(e, &app.rt, ui.ctx(), id, c.sid);
        let (w, h) = match (&big, c.facts.width) {
            (Some(Some(b)), _) => (b.resolution_vec2().x, b.resolution_vec2().y),
            (_, n) if n > 0 => (c.facts.width as f32, c.facts.height as f32),
            _ => small.as_ref().map_or((640.0, 400.0), |s| (s.resolution_vec2().x, s.resolution_vec2().y)),
        };
        let (w, h) = if self.turned % 2 == 1 { (h, w) } else { (w, h) };
        let one = 1.0 / ui.ctx().pixels_per_point();
        let fit = (room.width() - 24.0).max(10.0) / w;
        let fit = fit.min(room.height() / h).min(if video { 9.0 } else { one.max(0.01) }).max(0.001);
        let (scroll, zoom, at) = ui.input(|i| (i.smooth_scroll_delta().y, i.zoom_delta(), i.pointer.hover_pos()));
        let by = zoom * (scroll * 0.004).exp();
        if by != 1.0 && !video {
            let new = (self.zoom * by).clamp(1.0, 24.0);
            // The spot under the pointer stays there.
            let p = at.unwrap_or(room.center()) - room.center();
            self.off = p - (p - self.off) * (new / self.zoom);
            self.zoom = new;
        }
        if bg.dragged() && self.zoom > 1.0 {
            self.off += bg.drag_delta();
        }
        let size = vec2(w, h) * fit * self.zoom;
        let limit = ((size - room.size()) / 2.0).max(Vec2::ZERO);
        self.off = self.off.clamp(-limit, limit);
        let r = Rect::from_center_size(room.center() + self.off, size);
        let p = ui.painter().with_clip_rect(room);
        match (&big, &small) {
            (Some(Some(b)), _) => turned(&p, b, r, self.turned),
            (_, Some(s)) => turned(&p, s, r, self.turned),
            _ => {
                p.rect_filled(r, 8.0, t.soft);
                icon(&p, Ic::Photo, r.center(), 40.0, t.sub);
            }
        }
        if !video && big.is_none() {
            let far = self.asked.iter().find(|a| a.id == id).map(|a| (a.got.load(Relaxed), a.size));
            let s = match far {
                Some((n, all)) if n >= all => "Opening the full picture…".to_string(),
                Some((n, all)) => format!("Loading the full picture, {}", show::part_of(n, all)),
                None => "Loading the full picture…".to_string(),
            };
            ui.ctx().request_repaint_after(Duration::from_millis(250));
            let s = s.as_str();
            let g = line(ui.painter(), s, 12.5, W::N, t.ink, 300.0);
            let b = Rect::from_center_size(pos2(full.center().x, full.bottom() - 34.0), g.size() + vec2(24.0, 12.0));
            ui.painter().rect_filled(b, 14.0, Color32::from_black_alpha(170));
            if let Some((n, all)) = far {
                let bar = Rect::from_min_size(pos2(b.left() + 12.0, b.bottom() + 4.0), vec2(b.width() - 24.0, 3.0));
                ui.painter().rect_filled(bar, 1.5, Color32::from_black_alpha(170));
                ui.painter().rect_filled(Rect::from_min_size(bar.min, vec2(bar.width() * n as f32 / all.max(1) as f32, 3.0)), 1.5, t.button);
            }
            text(ui.painter(), b.center(), Align2::CENTER_CENTER, s, 12.5, W::N, t.ink, 300.0);
        }
        if matches!(big, Some(None)) {
            text(ui.painter(), pos2(full.center().x, full.bottom() - 34.0), Align2::CENTER_CENTER, "The full picture can't be shown. This is the preview.", 13.0, W::N, t.sub, 500.0);
        }
        let mut stay = true;
        if video {
            let q = ui.interact(Rect::from_center_size(room.center(), vec2(84.0, 84.0)), EId::unique("play"), Sense::click());
            ui.painter().circle_filled(room.center(), if q.hovered() { 40.0 } else { 37.0 }, t.button);
            play(ui.painter(), room.center(), 14.0, Color32::WHITE);
            named(&q, "Play");
            if q.clicked() || !self.quiet && ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Space) || i.consume_key(Modifiers::NONE, Key::Enter)) {
                if !self.play(app, e, ui, id, None) {
                    acts.push(Act::Outside(id));
                }
            }
        } else if self.since.elapsed() < Duration::from_millis(500) {
            // Opened with two clicks: the second one isn't for the picture.
        } else if bg.double_clicked() {
            (self.zoom, self.off) = if self.zoom > 1.0 { (1.0, Vec2::ZERO) } else { ((one / fit).max(2.0), Vec2::ZERO) };
        } else if bg.clicked() && !r.contains(at.unwrap_or(r.center())) {
            stay = false;
        }

        // The bar on top.
        let head = Rect::from_min_size(full.min, vec2(full.width(), 54.0));
        ui.painter().rect_filled(head, 0.0, Color32::from_rgb(10, 14, 18));
        let mut right = head.right() - 8.0;
        let mut put = |ui: &mut Ui, i: Ic, tip: &str| {
            right -= 38.0;
            icon_button(ui, &t, Rect::from_min_size(pos2(right, head.top() + 9.0), vec2(36.0, 36.0)), i, tip, t.ink).clicked()
        };
        if put(ui, Ic::Close, "Close") {
            stay = false;
        }
        if put(ui, Ic::Down, "Save a copy") {
            acts.push(Act::Copy(vec![id]));
        }
        if put(ui, Ic::Eye, "Open with another program") {
            acts.push(Act::Outside(id));
        }
        if put(ui, Ic::Folder, "Go to its folder") {
            acts.push(Act::Find(id));
            stay = false;
        }
        right -= 38.0;
        if self.love(e, ui, Rect::from_min_size(pos2(right, head.top() + 9.0), vec2(36.0, 36.0)), id) {
            acts.push(Act::Love(vec![id], !item.pinned));
        }
        let x = head.left() + 18.0;
        text(ui.painter(), pos2(x, head.top() + 19.0), Align2::LEFT_CENTER, &item.name, 14.0, W::M, t.ink, right - x - 20.0);
        let mut s = format!("{}, {}", show::full(item.modified), show::size(c.size));
        if self.ids.len() > 1 {
            s += &format!(", {} of {}", self.at + 1, self.ids.len());
        }
        text(ui.painter(), pos2(x, head.top() + 37.0), Align2::LEFT_CENTER, &s, 12.0, W::N, t.sub, right - x - 20.0);

        for (by, i, tip, x, on) in [(-1, Ic::Prev, "Previous", full.left() + 34.0, self.at > 0), (1, Ic::Next, "Next", full.right() - 34.0, self.at + 1 < self.ids.len())] {
            if on {
                let b = Rect::from_center_size(pos2(x, room.center().y), vec2(44.0, 44.0));
                ui.painter().circle_filled(b.center(), 21.0, Color32::from_black_alpha(120));
                if icon_button(ui, &t, b, i, tip, t.ink).clicked() {
                    self.turn(by);
                }
            }
        }
        if !self.menu(app, e, ui, &bg, id, &item.name, video, acts) {
            stay = false;
        }
        let quiet = self.quiet || !stay;
        let hit = |k: Key| !quiet && ui.input_mut(|i| i.consume_key(Modifiers::NONE, k));
        if hit(Key::ArrowRight) || hit(Key::ArrowDown) {
            self.turn(1);
        }
        if hit(Key::ArrowLeft) || hit(Key::ArrowUp) {
            self.turn(-1);
        }
        if hit(Key::Escape) {
            stay = false;
        }
        stay
    }
}

/// A picture that fills `r`, turned to the right `n` times.
fn turned(p: &egui::Painter, tex: &TextureHandle, r: Rect, n: usize) {
    if n == 0 {
        return picture(p, tex, r, 0.0.into());
    }
    let ends = [pos2(0.0, 0.0), pos2(1.0, 0.0), pos2(1.0, 1.0), pos2(0.0, 1.0)];
    let mut m = egui::Mesh::with_texture(tex.id());
    for (i, at) in [r.left_top(), r.right_top(), r.right_bottom(), r.left_bottom()].into_iter().enumerate() {
        m.vertices.push(egui::epaint::Vertex { pos: at, uv: ends[(i + 4 - n) % 4], color: Color32::WHITE });
    }
    m.add_triangle(0, 1, 2);
    m.add_triangle(0, 2, 3);
    p.add(m);
}

fn loved(e: &Engine, id: Id) -> bool {
    e.look(|ix| ix.get(id).is_some_and(|i| i.pinned))
}

/// Kinds our own reader doesn't know, such as HEIC and AVIF.
pub fn other(b: &[u8], most: u32) -> Option<egui::ColorImage> {
    use std::io::Write;
    use std::process::{Command, Stdio};
    let mut c = Command::new("ffmpeg").args(["-v", "error", "-i", "pipe:0", "-frames:v", "1", "-f", "image2pipe", "-c:v", "png", "-"]).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().ok()?;
    let mut to = c.stdin.take()?;
    std::thread::scope(|s| {
        s.spawn(move || {
            let _ = to.write_all(b);
        });
        let o = c.wait_with_output().ok()?;
        unpack(&o.stdout, most)
    })
}
