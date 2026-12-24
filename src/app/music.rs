//! Music and recordings: a list that plays on by itself, and the bar at the
//! bottom to steer it with.

use super::film::FromShelf;
use super::files::Files;
use super::theme::*;
use super::widgets::*;
use super::{App, Window, show};
use crate::engine::Engine;
use crate::model::Id;
use crate::video::{Player, Sounds, State};
use eframe::egui::{self, Align2, Id as EId, Rect, Sense, Stroke, Ui, pos2, vec2};
use parking_lot::Mutex;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::Notify;
use tokio::task::AbortHandle;

pub const TALL: f32 = 54.0;
const SPEEDS: [f64; 7] = [0.5, 0.75, 0.9, 1.0, 1.25, 1.5, 2.0];
/// The next one is fetched in advance if it's no larger.
const AHEAD: u64 = 80 << 20;
/// Where one stopped matters in lessons, not in songs: seconds.
const LONG: f64 = 600.0;

/// What's playing. It lives apart from the window and what's shown in it.
pub struct Music {
    all: Arc<Inner>,
    follow: AbortHandle,
}

struct Inner {
    sounds: Sounds,
    e: Arc<Engine>,
    rt: tokio::runtime::Handle,
    now: Mutex<Now>,
}

struct Now {
    list: Vec<Id>,
    at: usize,
    player: Option<Player>,
    fill: Option<AbortHandle>,
    volume: f64,
    muted: bool,
    speed: f64,
}

impl Drop for Now {
    fn drop(&mut self) {
        if let Some(f) = self.fill.take() {
            f.abort();
        }
    }
}

impl Drop for Music {
    fn drop(&mut self) {
        self.follow.abort();
        let mut n = self.all.now.lock();
        self.all.keep(&n);
        n.player = None;
        if let Some(f) = n.fill.take() {
            f.abort();
        }
    }
}

impl Inner {
    fn play(&self, n: &mut Now, at: usize) {
        self.keep(n);
        let id = n.list[at];
        n.at = at;
        let start = self.e.look(|ix| ix.spot(id)).map_or(0.0, |s| s.0);
        if let Some(f) = n.fill.take() {
            f.abort();
        }
        n.player = Some(self.sounds.play(FromShelf::new(&self.e, &self.rt, id), start, n.volume, n.muted, n.speed));
        let (e, next) = (self.e.clone(), n.list.get(at + 1).copied().filter(|i| self.e.size(*i) <= AHEAD));
        n.fill = Some(
            self.rt
                .spawn(async move {
                    e.clone().fill(id).await;
                    if let Some(i) = next {
                        e.fill(i).await;
                    }
                })
                .abort_handle(),
        );
    }

    /// Keeps in mind where it is.
    fn keep(&self, n: &Now) {
        let (Some(id), Some(s)) = (n.list.get(n.at), n.player.as_ref().map(Player::state)) else { return };
        if s.loaded && s.length >= LONG && (s.at > 0.0 || s.ended) {
            self.e.stopped_at(*id, if s.ended { s.length } else { s.at }, s.length);
        }
    }

    /// One step on or back, past those that aren't there any more.
    fn step(&self, n: &mut Now, back: bool) -> bool {
        let there = |i: &usize| self.e.look(|ix| ix.get(n.list[*i]).is_some() && !ix.in_trash(n.list[*i]));
        let to = if back { (0..n.at).rev().find(there) } else { (n.at + 1..n.list.len()).find(there) };
        if let Some(i) = to {
            self.play(n, i);
        }
        to.is_some()
    }
}

/// What the bar shows.
pub struct Seen {
    pub id: Id,
    pub at: usize,
    pub of: usize,
    pub state: State,
}

impl Music {
    pub(super) fn new(e: &Arc<Engine>, rt: &tokio::runtime::Handle, window: &Window, set: &crate::home::Settings) -> Result<Music, &'static str> {
        let go = Arc::new(Notify::new());
        let (g, w) = (go.clone(), window.clone());
        let sounds = Sounds::new(move || {
            g.notify_one();
            // It tells every step of the clock; that needn't be drawn.
            if let Some(c) = w.lock().as_ref() {
                c.request_repaint_after(Duration::from_millis(150));
            }
        })?;
        let now = Now { list: vec![], at: 0, player: None, fill: None, volume: set.volume, muted: set.muted, speed: set.speed };
        let all = Arc::new(Inner { sounds, e: e.clone(), rt: rt.clone(), now: Mutex::new(now) });
        // Here and not where it's drawn, as there may be no window.
        let weak = Arc::downgrade(&all);
        let follow = rt.spawn(async move {
            let mut kept = Instant::now();
            loop {
                go.notified().await;
                let Some(a) = weak.upgrade() else { return };
                let mut n = a.now.lock();
                if n.player.as_ref().is_some_and(|p| p.state().ended) {
                    // Watched to the end, whether or not there's another one.
                    a.keep(&n);
                    a.step(&mut n, false);
                } else if kept.elapsed() > Duration::from_secs(5) {
                    kept = Instant::now();
                    a.keep(&n);
                }
            }
        });
        Ok(Music { all, follow: follow.abort_handle() })
    }

    pub fn play(&self, list: Vec<Id>, id: Id) {
        let at = list.iter().position(|i| *i == id).unwrap_or(0);
        let mut n = self.all.now.lock();
        n.list = list;
        self.all.play(&mut n, at);
    }

    pub fn seen(&self) -> Option<Seen> {
        let n = self.all.now.lock();
        Some(Seen { id: *n.list.get(n.at)?, at: n.at, of: n.list.len(), state: n.player.as_ref()?.state() })
    }
    pub fn is_playing(&self) -> bool {
        self.seen().is_some_and(|s| !s.state.paused && !s.state.ended && s.state.problem.is_none())
    }

    pub fn pause(&self, on: bool) {
        if let Some(p) = &self.all.now.lock().player {
            p.pause(on);
        }
    }
    /// Plays, or stops for now. At the end it begins again.
    pub fn turn(&self) {
        let n = self.all.now.lock();
        let Some(p) = &n.player else { return };
        let s = p.state();
        if s.ended {
            p.seek(0.0, true);
        }
        p.pause(!s.ended && !s.paused);
    }
    pub fn next(&self) {
        self.all.step(&mut self.all.now.lock(), false);
    }
    /// Back to the beginning first, as everywhere.
    pub fn before(&self) {
        let mut n = self.all.now.lock();
        let late = n.player.as_ref().is_some_and(|p| p.state().at > 4.0);
        if late || !self.all.step(&mut n, true) {
            self.seek_in(&n, 0.0);
        }
    }
    fn seek_in(&self, n: &Now, to: f64) {
        if let Some(p) = &n.player {
            p.seek(to, true);
        }
    }
    fn seek(&self, to: f64) {
        self.seek_in(&self.all.now.lock(), to);
    }
    fn set(&self, volume: f64, muted: bool, speed: f64) {
        let mut n = self.all.now.lock();
        if let Some(p) = &n.player {
            if n.volume != volume {
                p.volume(volume);
            }
            if n.muted != muted {
                p.mute(muted);
            }
            if n.speed != speed {
                p.speed(speed);
            }
        }
        (n.volume, n.muted, n.speed) = (volume, muted, speed);
    }
}

impl App {
    /// Plays a track, and then those after it in the list.
    pub(super) fn play_music(&mut self, list: Vec<Id>, id: Id) {
        let Some(s) = &self.shelf else { return };
        if self.music.is_none() {
            self.music = Music::new(&s.engine, &self.rt, &self.window, &self.set).ok();
        }
        match &self.music {
            Some(m) => {
                m.play(list, id);
                if let Some((at, _)) = s.engine.look(|ix| ix.spot(id)) {
                    let s = format!("Going on from {}", show::length(at as u32));
                    self.say(s);
                }
            }
            // Without mpv another program has to do it.
            None => self.open_file(id),
        }
    }
}

impl Files {
    /// The bar at the bottom.
    pub(super) fn music_bar(&mut self, app: &mut App, e: &Arc<Engine>, ui: &mut Ui, r: Rect) {
        let t = app.t;
        let Some(s) = app.music.as_ref().and_then(Music::seen) else { return };
        let st = &s.state;
        let Some((name, place, sid)) = e.look(|ix| ix.get(s.id).map(|i| (i.name.clone(), ix.get(i.parent).map(|p| p.name.clone()), i.content.as_ref().map_or(Id::ROOT, |c| c.sid)))) else {
            app.music = None;
            return;
        };
        ui.painter().rect_filled(r, 0.0, if t.dark { t.side } else { t.bg });
        ui.painter().hline(r.x_range(), r.top(), Stroke::new(1.0, if t.dark { t.rail } else { t.line }));
        let y = r.top() + 29.0;
        let mid = r.center().x;
        let mut stop = false;
        let mut set = (app.set.volume, app.set.muted, app.set.speed);

        // Stop, how loud, how fast, and the clock, from the right.
        let mut right = r.right() - 8.0;
        let mut place_at = |w: f32| {
            right -= w;
            Rect::from_min_size(pos2(right, y - 16.0), vec2(w, 32.0))
        };
        if icon_button(ui, &t, place_at(32.0), Ic::Close, "Stop", t.sub).clicked() {
            stop = true;
        }
        if r.width() > 860.0 {
            let b = place_at(84.0);
            let b = Rect::from_center_size(b.center() - vec2(4.0, 0.0), vec2(64.0, 20.0));
            let mut v = if set.1 { 0.0 } else { (set.0 / 100.0) as f32 };
            if slide(ui, &t, b, "How loud", &mut v).0 {
                set = ((v * 100.0) as f64, v == 0.0, set.2);
            }
        }
        if icon_button(ui, &t, place_at(32.0), if set.1 || set.0 < 1.0 { Ic::Mute } else { Ic::Sound }, if set.1 { "Sound on" } else { "Sound off" }, t.sub).clicked() {
            set.1 = !set.1;
        }
        let fast = |v: f64| format!("{v}×");
        let b = place_at(46.0);
        let q = ui.interact(b, EId::unique("how fast"), Sense::click());
        named(&q, "Speed");
        if q.hovered() || q.has_focus() {
            ui.painter().rect_filled(b.shrink2(vec2(2.0, 3.0)), 7.0, t.ink.gamma_multiply(0.07));
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        text(ui.painter(), b.center(), Align2::CENTER_CENTER, &fast(set.2), 12.5, W::M, if set.2 == 1.0 { t.sub } else { t.link }, 46.0);
        egui::Popup::menu(&q).show(|ui| {
            for v in SPEEDS {
                if choice(ui, &t, &fast(v), v == set.2, None, 96.0) {
                    set.2 = v;
                    ui.close();
                }
            }
        });
        q.on_hover_text("Speed");
        let grab_id = EId::unique("music grab");
        let grab: Option<f64> = ui.data(|d| d.get_temp(grab_id));
        let at = grab.unwrap_or(if st.ended { st.length } else { st.at }).clamp(0.0, st.length.max(0.0));
        let clock = if st.length > 0.0 { format!("{} / {}", show::length(if st.ended { st.length.round() as u32 } else { at as u32 }), show::length(st.length.round() as u32)) } else { String::new() };
        let c = text(ui.painter(), pos2(right - 6.0, y), Align2::RIGHT_CENTER, &clock, 12.5, W::N, t.sub, 120.0);

        // In the middle, or as far left as the clock pushes them.
        let mid = mid.min(c.left() - 66.0);
        let m = app.music.as_ref().expect("just seen");
        let small = |x: f32| Rect::from_center_size(pos2(x, y), vec2(32.0, 32.0));
        if icon_button(ui, &t, small(mid - 38.0), Ic::Before, "Previous", t.ink).clicked() {
            m.before();
        }
        let q = ui.interact(small(mid).expand(1.0), EId::unique("music turn"), Sense::click());
        let going = !st.paused && !st.ended;
        named(&q, if going { "Pause" } else { "Play" });
        let h = ui.ctx().animate_bool_with_time(q.id, q.hovered() || q.has_focus(), 0.1);
        ui.painter().circle_filled(pos2(mid, y), 16.5, mix(t.button, egui::Color32::WHITE, h * 0.12));
        icon(ui.painter(), if going { Ic::Pause } else { Ic::Resume }, pos2(mid + if going { 0.0 } else { 1.0 }, y), 16.0, Th::ON);
        if (st.waiting || !st.loaded) && st.problem.is_none() {
            let a = ui.input(|i| i.time) as f32 * 4.0;
            ui.painter().add(egui::Shape::line((0..20).map(|i| pos2(mid, y) + egui::Vec2::angled(a + i as f32 * 0.12) * 19.0).collect(), Stroke::new(2.0, t.accent)));
            ui.ctx().request_repaint_after(Duration::from_millis(33));
        }
        if q.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        if q.clicked() {
            m.turn();
        }
        if icon_button(ui, &t, small(mid + 38.0), Ic::After, "Next", if s.at + 1 < s.of { t.ink } else { t.sub.gamma_multiply(0.5) }).clicked() {
            m.next();
        }

        // What it is. A click goes there.
        let k = Rect::from_center_size(pos2(r.left() + 30.0, y), vec2(36.0, 36.0));
        match self.pics.get(e, &app.rt, ui.ctx(), s.id, sid) {
            Some(x) => picture(ui.painter(), &x, k, 7.0.into()),
            None => disc(ui.painter(), k.center(), 36.0, show::kind_colour(crate::media::Kind::Sound), Ic::Music),
        }
        let x = k.right() + 10.0;
        let room = mid - 64.0 - x;
        if room > 30.0 {
            let title = name.rsplit_once('.').map_or(&name[..], |n| n.0);
            let a = text(ui.painter(), pos2(x, y - 8.5), Align2::LEFT_CENTER, title, 13.0, W::M, t.ink, room);
            let place = place.unwrap_or_else(|| self.top_name().into());
            let (under, ink) = match &st.problem {
                Some(p) => (p.clone(), t.warn),
                None if s.of > 1 => (format!("{} of {}, {place}", s.at + 1, s.of), t.sub),
                None => (place, t.sub),
            };
            let b = text(ui.painter(), pos2(x, y + 9.0), Align2::LEFT_CENTER, &under, 12.0, W::N, ink, room);
            let q = ui.interact(a.union(b), EId::unique("music title"), Sense::click());
            named(&q, "Show it in its folder");
            if q.hovered() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            }
            if q.clicked() {
                self.push(super::files::Act::Find(s.id));
            }
            q.on_hover_text(st.problem.clone().unwrap_or(name));
        }

        // The line to drag on, along the top.
        let l = Rect::from_min_max(r.min, pos2(r.right(), r.top() + 3.0));
        let q = ui.interact(l.expand2(vec2(0.0, 5.0)), EId::unique("music line"), Sense::click_and_drag());
        named(&q, "Where it is");
        let near = ui.ctx().animate_bool_with_time(q.id, q.hovered() || grab.is_some(), 0.1);
        let share = |v: f64| if st.length > 0.0 { (v / st.length).clamp(0.0, 1.0) as f32 } else { 0.0 };
        let thick = 2.5 + 2.0 * near;
        let track = |to: f32, c| ui.painter().rect_filled(Rect::from_min_size(l.min, vec2(l.width() * to, thick)), 0.0, c);
        track(1.0, mix(t.soft, t.sub, 0.25));
        track(share(at), t.accent);
        if near > 0.0 {
            ui.painter().circle_filled(pos2(l.left() + l.width() * share(at), l.top() + thick / 2.0), 5.5 * near, t.accent);
        }
        if st.length > 0.0 {
            let under = |p: egui::Pos2| ((p.x - l.left()) / l.width()).clamp(0.0, 1.0) as f64 * st.length;
            if q.hovered() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            }
            if let Some(p) = q.interact_pointer_pos() {
                if q.dragged() {
                    ui.data_mut(|d| d.insert_temp(grab_id, under(p)));
                } else if q.clicked() {
                    m.seek(under(p).min(st.length - 0.1));
                }
            }
            if q.drag_stopped()
                && let Some(v) = ui.data_mut(|d| d.remove_temp::<f64>(grab_id))
            {
                m.seek(v.min(st.length - 0.1));
            }
        }

        if set != (app.set.volume, app.set.muted, app.set.speed) {
            let speed = set.2 != app.set.speed;
            // Moving it up from nothing means to hear something.
            if set.0 > 0.0 && set.0 != app.set.volume {
                set.1 = false;
            }
            m.set(set.0, set.1, set.2);
            (app.set.volume, app.set.muted, app.set.speed) = set;
            if speed {
                app.save();
            }
        }
        if stop {
            app.music = None;
        }
    }
}

/// Three bars that move while something plays.
pub fn dancing(ui: &Ui, c: egui::Pos2, size: f32, going: bool, ink: egui::Color32) {
    static BEGAN: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    let s = BEGAN.get_or_init(Instant::now).elapsed().as_secs_f32();
    let (w, tall) = (size * 0.17, size * 0.8);
    for n in 0..3 {
        let h = if going { 0.35 + 0.65 * (s * (5.0 + n as f32 * 1.3) + n as f32 * 2.1).sin().abs() } else { 0.3 };
        let x = c.x + (n as f32 - 1.0) * w * 1.75;
        let foot = c.y + tall / 2.0;
        ui.painter().rect_filled(Rect::from_min_max(pos2(x - w / 2.0, foot - tall * h), pos2(x + w / 2.0, foot)), w * 0.3, ink);
    }
    if going {
        ui.ctx().request_repaint_after(Duration::from_millis(60));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::Limits;
    use crate::remote::Remote;

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_list_plays_on_without_a_window() {
        let d = crate::test_dir();
        let track = |n: &str| {
            let p = d.path().join(n);
            let ok = std::process::Command::new("ffmpeg").args(["-v", "error", "-f", "lavfi", "-i", "sine=f=300:d=0.6"]).arg(&p).status().is_ok_and(|s| s.success());
            ok.then_some(p)
        };
        let (Some(a), Some(b), Ok(())) = (track("a.wav"), track("b.wav"), crate::video::there()) else { return };
        let fake = crate::fake::Fake::new(d.path().join("tg"));
        let e = Engine::open(&d.path().join("shelf"), &crate::crypto::RecoveryKey::new_random(), Remote::Fake(fake), 1, Limits::default(), 3).unwrap();
        for p in [&a, &b] {
            e.add_path(Id::ROOT, p);
        }
        let ids: Vec<Id> = ["a.wav", "b.wav"].iter().map(|n| e.look(|ix| ix.find(n)).unwrap()).collect();
        // Silent, as this may run while someone's listening to something.
        let set = crate::home::Settings { muted: true, ..Default::default() };
        let m = Music::new(&e, &tokio::runtime::Handle::current(), &Default::default(), &set).unwrap();
        m.play(ids.clone(), ids[0]);
        let began = Instant::now();
        let mut seen = vec![];
        while !m.seen().is_some_and(|s| s.at == 1 && s.state.ended) {
            let s = m.seen().unwrap();
            // Without anything that makes sound there's nothing to test.
            if s.state.problem.is_some() || began.elapsed().as_secs() > 15 {
                assert!(!s.state.sound, "stuck at {} with {:?}", s.at, s.state);
                return;
            }
            if seen.last() != Some(&s.id) {
                seen.push(s.id);
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert_eq!(seen, ids);
        // From the end it begins again, and one back is the first.
        m.turn();
        m.before();
        assert!(!m.seen().unwrap().state.ended);
    }
}
