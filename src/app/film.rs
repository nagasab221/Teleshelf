//! A film in the window: the picture and what one steers it with.

use super::files::bar;
use super::theme::*;
use super::widgets::*;
use super::{App, show};
use crate::crypto::BLOCK_PLAIN;
use crate::engine::Engine;
use crate::engine::ReadError;
use crate::model::Id;
use crate::video::{Cinema, Display, Feed, Find, Picture, Player};
use eframe::egui::{self, Align2, Color32, Id as EId, Key, Modifiers, Rect, Sense, Ui, pos2, vec2};
use eframe::{egui_glow, glow};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::time::{Duration, Instant};

/// The window's OpenGL, and the engine for films once one was opened.
pub struct Gfx {
    cinema: Option<Cinema>,
    /// The last film was on.
    used: Instant,
    gl: Arc<glow::Context>,
    find: Arc<Find>,
    display: Display,
}

impl Gfx {
    pub fn new(cc: &eframe::CreationContext) -> Option<Gfx> {
        #[cfg(not(target_os = "linux"))]
        let display = Display::Other;
        #[cfg(target_os = "linux")]
        use raw_window_handle::{HasDisplayHandle, RawDisplayHandle};
        #[cfg(target_os = "linux")]
        let display = match cc.display_handle().ok().map(|h| h.as_raw()) {
            Some(RawDisplayHandle::Wayland(d)) => Display::Wayland(d.display.as_ptr()),
            Some(RawDisplayHandle::Xlib(d)) => d.display.map_or(Display::Other, |d| Display::X11(d.as_ptr())),
            _ => Display::Other,
        };
        Some(Gfx { cinema: None, used: Instant::now(), gl: cc.gl.clone()?, find: cc.get_proc_address.clone()?, display })
    }
}

impl Gfx {
    /// Lets go of the graphics card some time after the last film, when it
    /// won't be noticed. Called once a frame.
    pub fn rest(&mut self, ctx: &egui::Context) {
        if self.cinema.is_some() && self.used.elapsed() > Duration::from_secs(90) && ctx.input(|i| i.pointer.time_since_last_movement() > 2.0) {
            self.cinema = None;
        }
    }
}

/// A file on the shelf, read piece by piece as mpv asks for it.
pub(super) struct FromShelf {
    e: Arc<Engine>,
    rt: tokio::runtime::Handle,
    id: Id,
    size: u64,
    stop: AtomicBool,
    stopped: tokio::sync::Notify,
}

impl FromShelf {
    pub(super) fn new(e: &Arc<Engine>, rt: &tokio::runtime::Handle, id: Id) -> Arc<FromShelf> {
        Arc::new(FromShelf { e: e.clone(), rt: rt.clone(), id, size: e.size(id), stop: AtomicBool::new(false), stopped: Default::default() })
    }
}

impl Feed for FromShelf {
    fn size(&self) -> u64 {
        self.size
    }
    fn read(&self, at: u64, buf: &mut [u8]) -> Result<usize, ()> {
        if at >= self.size {
            return Ok(0);
        }
        // Up to where the next piece begins: that one may not be here yet.
        let piece = BLOCK_PLAIN as u64;
        let n = (buf.len() as u64).min(piece - at % piece) as usize;
        self.rt.block_on(async {
            loop {
                let stopped = self.stopped.notified();
                if self.stop.load(SeqCst) {
                    return Err(());
                }
                self.e.ahead(self.id, at / piece + 1, 3);
                let r = tokio::select! {
                    r = self.e.read(self.id, at, n, Duration::from_secs(30)) => r,
                    _ = stopped => return Err(()),
                };
                match r {
                    Ok(b) if !b.is_empty() => {
                        buf[..b.len()].copy_from_slice(&b);
                        return Ok(b.len());
                    }
                    // It goes on once the connection is back.
                    Err(ReadError::Offline) => tokio::time::sleep(Duration::from_secs(1)).await,
                    _ => return Err(()),
                }
            }
        })
    }
    fn cancel(&self) {
        self.stop.store(true, SeqCst);
        self.stopped.notify_waiters();
    }
}

/// Short clips always begin at the beginning: seconds.
const LONG: f64 = 180.0;

pub struct Film {
    player: Player,
    /// The file that's played.
    id: Id,
    /// The mouse moved last.
    moved: Instant,
    /// Where the knob is while it's dragged.
    grab: Option<f64>,
    asked: Instant,
    /// How much of the bars is to be seen.
    pub shown: f32,
    fill: tokio::task::AbortHandle,
    /// What it's a film of: the small version counts as the same.
    of: (Arc<Engine>, Id),
    kept: Instant,
    /// Where it went on from, to be told for a moment.
    from: Option<f64>,
    /// Something's in front of it that the keys are for.
    pub quiet: bool,
    began: Instant,
    frames: u32,
}

impl Drop for Film {
    fn drop(&mut self) {
        self.keep();
        self.fill.abort();
    }
}

impl Film {
    pub fn new(app: &mut App, e: &Arc<Engine>, ctx: &egui::Context, of: Id, id: Id, start: Option<f64>) -> Result<Film, &'static str> {
        // One sound at a time.
        if let Some(m) = &app.music {
            m.pause(true);
        }
        let feed = FromShelf::new(e, &app.rt, id);
        let g = app.gfx.as_mut().ok_or("There's nothing to draw a video with here.")?;
        if g.cinema.is_none() {
            let c = ctx.clone();
            g.cinema = Some(Cinema::new(g.gl.clone(), move || c.request_repaint())?);
        }
        let from = if start.is_none() { e.look(|ix| ix.spot(of)).map(|s| s.0) } else { None };
        let start = start.or(from).unwrap_or(0.0);
        let player = g.cinema.as_ref().expect("just made").play(feed, start, app.set.volume, app.set.muted);
        let fill = app.rt.spawn(e.clone().fill(id)).abort_handle();
        Ok(Film { player, of: (e.clone(), of), kept: Instant::now(), from, quiet: false, id, moved: Instant::now(), grab: None, asked: Instant::now(), shown: 1.0, fill, began: Instant::now(), frames: 0 })
    }

    /// For tests: how it's going.
    #[cfg(debug_assertions)]
    pub fn says(&self) -> String {
        let s = self.player.state();
        format!("film {}x{} at {:.2} of {:.2} ahead {:.1} {}{}{}{} with {:?} sound {} {:?}", s.width, s.height, s.at, s.length, s.ahead, if s.loaded { "loaded " } else { "" }, if s.paused { "paused " } else { "" }, if s.waiting { "waiting " } else { "" }, if s.ended { "ended " } else { "" }, s.helper, s.sound, s.problem)
    }
    /// Keeps in mind where it is, for the next time.
    fn keep(&self) {
        let s = self.player.state();
        if s.loaded && s.length >= LONG && (s.at > 0.0 || s.ended) {
            self.of.0.stopped_at(self.of.1, if s.ended { s.length } else { s.at }, s.length);
        }
    }
    /// Where it is, in seconds.
    pub fn at(&self) -> f64 {
        self.player.state().at
    }
    pub fn playing(&self) -> bool {
        let s = self.player.state();
        s.loaded && !s.paused && !s.ended && s.problem.is_none()
    }
    pub fn problem(&self) -> Option<String> {
        self.player.state().problem
    }

    /// The picture, as large as fits in `room`. `still` is shown until then.
    pub fn picture(&mut self, app: &mut App, ui: &Ui, room: Rect, still: Option<&egui::TextureHandle>) {
        let Some(g) = &mut app.gfx else { return };
        g.used = Instant::now();
        let Some(cinema) = &mut g.cinema else { return };
        let s = self.player.state();
        let k = ui.ctx().pixels_per_point();
        let (w, h) = if s.width > 0.0 && s.height > 0.0 { (s.width as f32, s.height as f32) } else { (16.0, 9.0) };
        let by = (room.width() / w).min(room.height() / h);
        // On whole pixels, so that it stays sharp.
        let px = |x: f32| (x * k).round().max(1.0);
        let size = (px(w * by) as u32, px(h * by) as u32);
        let r = Rect::from_center_size(room.center(), vec2(size.0 as f32, size.1 as f32) / k);
        let r = Rect::from_min_size(pos2((r.min.x * k).round() / k, (r.min.y * k).round() / k), r.size());
        self.frames += 1;
        // The still is on the screen before the graphics card gets ready.
        let p = if cinema.is_ready() || self.frames > 2 { cinema.draw(&*g.find, g.display, size) } else { None };
        let Some(p) = p.filter(|_| s.loaded && s.width > 0.0 && (s.at > 0.0 || s.paused || s.ended || !s.waiting)) else {
            if let Some(i) = still {
                let v = i.resolution_vec2();
                let v = v * (room.width() / v.x).min(room.height() / v.y);
                picture(ui.painter(), i, Rect::from_center_size(room.center(), v), 0.0.into());
            }
            if self.frames <= 3 {
                ui.ctx().request_repaint();
            }
            return;
        };
        let show = move |i: egui::PaintCallbackInfo, painter: &egui_glow::Painter| {
            let v = i.viewport_in_pixels();
            Picture::show(&p, painter.gl(), [v.left_px, v.from_bottom_px, v.width_px, v.height_px]);
        };
        ui.painter().add(egui::PaintCallback { rect: r, callback: Arc::new(egui_glow::CallbackFn::new(show)) });
    }

    /// Whether the bars are to be seen.
    pub fn awake(&self) -> bool {
        let s = self.player.state();
        s.paused || s.ended || self.grab.is_some() || !s.loaded || self.moved.elapsed() < Duration::from_millis(2500)
    }

    /// Everything over the picture. `room` is where it is, `full` the window.
    /// True if it should take the whole screen, or no longer.
    pub fn controls(&mut self, app: &mut App, e: &Arc<Engine>, ui: &mut Ui, t: &Th, full: Rect, bg: &egui::Response, more: Option<(&str, bool)>) -> (bool, bool) {
        let s = self.player.state();
        if ui.input(|i| i.pointer.delta() != egui::Vec2::ZERO || i.pointer.any_down()) {
            self.moved = Instant::now();
        }
        let shown = ui.ctx().animate_bool_with_time(EId::unique("film bars"), self.awake(), 0.18);
        self.shown = shown;
        if self.awake() {
            ui.ctx().request_repaint_after(Duration::from_millis(400));
        } else if shown == 0.0 && ui.rect_contains_pointer(full) {
            ui.ctx().set_cursor_icon(egui::CursorIcon::None);
        }
        let (mut wide, mut other) = (false, false);
        let mut pause = bg.clicked();
        let mut to = None;
        // Keys.
        let quiet = self.quiet;
        let hit = |k: Key| !quiet && ui.input_mut(|i| i.consume_key(Modifiers::NONE, k));
        pause |= hit(Key::Space) || hit(Key::K);
        wide |= hit(Key::F) || bg.double_clicked();
        for (k, by) in [(Key::ArrowLeft, -5.0), (Key::ArrowRight, 5.0), (Key::J, -10.0), (Key::L, 10.0)] {
            if hit(k) {
                to = Some(s.at + by);
                self.moved = Instant::now();
            }
        }
        for (k, by) in [(Key::ArrowUp, 5.0), (Key::ArrowDown, -5.0)] {
            if hit(k) {
                self.set_volume(app, s.volume + by);
                self.moved = Instant::now();
            }
        }
        if hit(Key::M) {
            self.set_mute(app, !s.muted);
            self.moved = Instant::now();
        }

        if self.kept.elapsed() > Duration::from_secs(5) {
            self.kept = Instant::now();
            self.keep();
        }
        if let Some(v) = self.from.filter(|_| s.loaded && s.problem.is_none()) {
            let words = format!("Going on from {}", show::length(v as u32));
            let (a, b) = (line(ui.painter(), &words, 13.0, W::N, Color32::WHITE, 300.0).size().x, super::widgets::wide(ui, "Start over"));
            let r = Rect::from_min_size(pos2(full.left() + 18.0, full.bottom() - 112.0), vec2(a + b + 26.0, 36.0));
            ui.painter().rect_filled(r, 18.0, Color32::from_black_alpha(190));
            text(ui.painter(), pos2(r.left() + 16.0, r.center().y), Align2::LEFT_CENTER, &words, 13.0, W::N, Color32::WHITE, 300.0);
            if super::widgets::button_at(ui, t, Rect::from_min_size(pos2(r.right() - b - 4.0, r.top() + 3.0), vec2(b, 30.0)), "Start over", super::widgets::Kind::Link, true).clicked() {
                to = Some(0.0);
                self.from = None;
            } else if s.at > v + 7.0 || s.at + 1.0 < v {
                self.from = None;
            }
        }

        // Waiting, or loading at first.
        let (have, size) = e.here(self.id);
        if s.problem.is_none() && (!s.loaded || s.waiting) && self.began.elapsed() > Duration::from_millis(250) {
            let c = full.center();
            let p = ui.painter();
            p.circle_filled(c, 34.0, Color32::from_black_alpha(130));
            let a = ui.input(|i| i.time) as f32 * 4.0;
            p.add(egui::Shape::line((0..26).map(|i| c + egui::Vec2::angled(a + i as f32 * 0.14) * 20.0).collect(), egui::Stroke::new(3.0, Color32::WHITE)));
            ui.ctx().request_repaint_after(Duration::from_millis(16));
            if have < size {
                let speed = e.down.speed();
                let left = if speed > 20_000 { format!(", {}", show::wait((size - have) / speed)) } else { String::new() };
                let words = format!("Loading, {}{left}", show::part_of(have, size));
                let g = line(p, &words, 13.0, W::N, Color32::WHITE, full.width() - 60.0);
                let b = Rect::from_center_size(c + vec2(0.0, 56.0), g.size() + vec2(24.0, 12.0));
                p.rect_filled(b, 14.0, Color32::from_black_alpha(150));
                text(p, b.center(), Align2::CENTER_CENTER, &words, 13.0, W::N, Color32::WHITE, full.width() - 60.0);
            }
        }

        if shown > 0.0 && s.problem.is_none() {
            let mut ui = ui.new_child(egui::UiBuilder::new().max_rect(full));
            ui.multiply_opacity(shown);
            let ui = &mut ui;
            let foot = Rect::from_min_max(pos2(full.left(), full.bottom() - 78.0), full.max);
            fade(ui.painter(), foot, Color32::TRANSPARENT, Color32::from_black_alpha(200));
            // Clicks beside the buttons aren't for the picture.
            ui.interact(foot.with_min_y(foot.top() + 22.0), EId::unique("film foot"), Sense::click());
            let y = full.bottom() - 25.0;
            let mut x = full.left() + 14.0;
            let button = |ui: &mut Ui, x: f32, i: Ic, tip: &str| icon_button(ui, t, Rect::from_center_size(pos2(x + 18.0, y), vec2(36.0, 36.0)), i, tip, Color32::WHITE).clicked();
            let (i, tip) = if s.ended { (Ic::Retry, "Play again") } else if s.paused { (Ic::Resume, "Play") } else { (Ic::Pause, "Pause") };
            pause |= button(ui, x, i, tip);
            x += 40.0;
            let at = self.grab.unwrap_or(s.at).clamp(0.0, s.length.max(0.0));
            let clock = format!("{} / {}", show::length(at as u32), show::length(s.length.round() as u32));
            x = text(ui.painter(), pos2(x + 4.0, y), Align2::LEFT_CENTER, &clock, 12.5, W::N, Color32::WHITE, 200.0).right() + 10.0;

            let mut right = full.right() - 50.0;
            wide |= button(ui, right, Ic::Full, "Whole screen");
            if let Some((label, on)) = more {
                let w = super::widgets::wide(ui, label) - 6.0;
                right -= w + 6.0;
                let b = Rect::from_min_size(pos2(right, y - 13.0), vec2(w, 26.0));
                let q = ui.interact(b, EId::unique("film version"), Sense::click());
                named(&q, label);
                ui.painter().rect_filled(b, 13.0, if on { t.button } else { Color32::from_white_alpha(if q.hovered() { 50 } else { 30 }) });
                text(ui.painter(), b.center(), Align2::CENTER_CENTER, label, 12.5, W::M, Color32::WHITE, w);
                if q.hovered() {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                }
                other = q.clicked();
            }
            // How loud.
            if full.width() > 520.0 {
                right -= 92.0;
                let b = Rect::from_min_size(pos2(right, y - 10.0), vec2(78.0, 20.0));
                let q = ui.interact(b, EId::unique("film volume"), Sense::click_and_drag());
                let v = if s.muted { 0.0 } else { s.volume / 100.0 };
                bar(ui.painter(), Rect::from_center_size(b.center(), vec2(b.width(), 4.0)), v as f32, &Th { side: Color32::from_gray(70), ..*t });
                ui.painter().circle_filled(pos2(b.left() + b.width() * v as f32, y), 6.0, Color32::WHITE);
                if q.hovered() {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                }
                if let Some(p) = q.interact_pointer_pos()
                    && (q.dragged() || q.clicked())
                {
                    self.set_volume(app, ((p.x - b.left()) / b.width()) as f64 * 100.0);
                }
            }
            right -= 40.0;
            if button(ui, right, if s.muted || s.volume < 1.0 { Ic::Mute } else { Ic::Sound }, if s.muted { "Sound on" } else { "Sound off" }) {
                self.set_mute(app, !s.muted);
            }
            let _ = (x, right);

            // The line to drag on.
            let l = Rect::from_min_max(pos2(full.left() + 18.0, full.bottom() - 58.0), pos2(full.right() - 18.0, full.bottom() - 46.0));
            let q = ui.interact(l.expand2(vec2(4.0, 4.0)), EId::unique("film line"), Sense::click_and_drag());
            named(&q, "Where it is");
            let thick = 4.0 + 2.0 * ui.ctx().animate_bool_with_time(q.id, q.hovered() || self.grab.is_some(), 0.1);
            let track = |a: f32, b: f32, c: Color32| {
                ui.painter().rect_filled(Rect::from_min_max(pos2(l.left() + l.width() * a, l.center().y - thick / 2.0), pos2(l.left() + l.width() * b, l.center().y + thick / 2.0)), thick / 2.0, c)
            };
            let share = |v: f64| if s.length > 0.0 { (v / s.length).clamp(0.0, 1.0) as f32 } else { 0.0 };
            track(0.0, 1.0, Color32::from_white_alpha(50));
            track(0.0, if have >= size { 1.0 } else { share(s.ahead) }, Color32::from_white_alpha(70));
            track(0.0, share(at), t.accent);
            ui.painter().circle_filled(pos2(l.left() + l.width() * share(at), l.center().y), thick + 2.5, Color32::WHITE);
            let under = |p: egui::Pos2| ((p.x - l.left()) / l.width()).clamp(0.0, 1.0) as f64 * s.length;
            if q.hovered() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                if let Some(p) = ui.ctx().pointer_hover_pos()
                    && s.length > 0.0
                {
                    let words = show::length(under(p) as u32);
                    let b = Rect::from_center_size(pos2(p.x.clamp(full.left() + 34.0, full.right() - 34.0), l.top() - 16.0), vec2(line(ui.painter(), &words, 12.0, W::M, Color32::WHITE, 99.0).size().x + 14.0, 21.0));
                    ui.painter().rect_filled(b, 6.0, Color32::from_black_alpha(190));
                    text(ui.painter(), b.center(), Align2::CENTER_CENTER, &words, 12.0, W::M, Color32::WHITE, 99.0);
                }
            }
            if s.length > 0.0
                && let Some(p) = q.interact_pointer_pos()
            {
                let v = under(p);
                if q.dragged() {
                    // Shows roughly where it is on the way, not too often.
                    if self.grab.is_none_or(|g| (g - v).abs() > 0.2) && self.asked.elapsed() > Duration::from_millis(120) {
                        self.asked = Instant::now();
                        self.player.seek(v, false);
                    }
                    self.grab = Some(v);
                } else if q.clicked() {
                    to = Some(v);
                }
            }
            if q.drag_stopped() {
                to = self.grab.take();
            }
        } else {
            self.grab = None;
        }
        if let Some(v) = to {
            self.player.seek(v.clamp(0.0, (s.length - 0.1).max(0.0)), true);
        }
        // Two clicks are for the whole screen; the first one paused it.
        if bg.double_clicked() {
            pause = true;
        }
        if pause {
            self.moved = Instant::now();
            if s.ended {
                self.player.seek(0.0, true);
                self.player.pause(false);
            } else {
                self.player.pause(!s.paused);
            }
        }
        (wide, other)
    }

    fn set_volume(&self, app: &mut App, v: f64) {
        let v = v.clamp(0.0, 100.0);
        app.set.volume = v;
        self.player.volume(v);
        if v > 0.0 && app.set.muted {
            self.set_mute(app, false);
        }
    }
    fn set_mute(&self, app: &mut App, on: bool) {
        app.set.muted = on;
        self.player.mute(on);
    }
}
