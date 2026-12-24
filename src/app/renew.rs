//! "Update available": looks for new versions and puts them in place.

use super::theme::*;
use super::widgets::*;
use super::{App, Msg, Screen, files, show};
use crate::update::{self, New, VERSION};
use eframe::egui::{Align2, Id as EId, Rect, Sense, Stroke, StrokeKind, Ui, pos2, vec2};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::time::{Duration, Instant};

const HOUR: Duration = Duration::from_secs(3600);

#[derive(Default)]
enum Step {
    #[default]
    No,
    There,
    Getting(Arc<AtomicU64>, Arc<AtomicBool>),
    /// In place; it only has to be started.
    Ready,
    Failed(String),
}

pub struct Renew {
    new: Option<New>,
    step: Step,
    /// When to look the next time.
    next: Instant,
    looking: bool,
    /// The person asked, and wants an answer.
    asked: bool,
    answer: Option<String>,
    /// "Not now" was said; until then.
    quiet: Option<Instant>,
    pub restart: bool,
}

impl Default for Renew {
    fn default() -> Renew {
        // The start has enough to do.
        let first = if std::env::var_os("TELESHELF_UPDATES").is_some() { 1 } else { 20 };
        Renew { new: None, step: Step::No, next: Instant::now() + Duration::from_secs(first), looking: false, asked: false, answer: None, quiet: None, restart: false }
    }
}

impl App {
    /// Once in a while.
    pub(super) fn renew(&mut self) {
        let r = &self.renew;
        if self.set.updates && !r.looking && Instant::now() >= r.next && matches!(r.step, Step::No | Step::There | Step::Failed(_)) && update::possible() {
            self.look_for_update(false);
        }
    }

    pub(super) fn look_for_update(&mut self, asked: bool) {
        let r = &mut self.renew;
        r.asked |= asked;
        if asked {
            r.answer = None;
            r.quiet = None;
        }
        if r.looking {
            return;
        }
        r.looking = true;
        let post = self.post.clone();
        self.rt.spawn_blocking(move || post.send(Msg::Newest(update::look())));
    }

    pub(super) fn newest(&mut self, n: Result<Option<New>, String>) {
        let r = &mut self.renew;
        r.looking = false;
        let asked = std::mem::take(&mut r.asked);
        r.next = Instant::now() + if n.is_ok() { 6 * HOUR } else { HOUR };
        // It was begun meanwhile.
        if matches!(r.step, Step::Getting(..) | Step::Ready) {
            return;
        }
        match n {
            Ok(Some(n)) => {
                // One that's newer still is worth saying again.
                if r.new.as_ref().is_some_and(|o| o.version != n.version) {
                    r.quiet = None;
                }
                r.answer = Some(format!("{} is out", n.version));
                r.new = Some(n);
                r.step = Step::There;
                if asked && let Screen::Main(f) = &mut self.screen {
                    f.dialog = Some(super::dialogs::Dialog::News);
                }
            }
            Ok(None) => {
                (r.new, r.step) = (None, Step::No);
                r.answer = Some("This is the newest".into());
            }
            Err(e) => {
                r.answer = asked.then(|| "Couldn't check".into());
                if asked {
                    self.say(e);
                }
            }
        }
    }

    /// For the line in the settings.
    pub(super) fn update_answer(&self) -> String {
        match &self.renew {
            r if r.looking && r.asked => "Checking…".into(),
            Renew { step: Step::Getting(..), .. } => "Getting it…".into(),
            Renew { step: Step::Ready, .. } => "Ready to restart".into(),
            r => r.answer.clone().unwrap_or_else(|| format!("Version {VERSION}")),
        }
    }

    pub(super) fn new_version(&self) -> Option<&New> {
        self.renew.new.as_ref()
    }

    pub(super) fn get_update(&mut self) {
        let Some(new) = self.renew.new.clone() else { return };
        if matches!(self.renew.step, Step::Getting(..) | Step::Ready) {
            return;
        }
        let (got, stop) = (Arc::new(AtomicU64::new(0)), Arc::new(AtomicBool::new(false)));
        self.renew.step = Step::Getting(got.clone(), stop.clone());
        self.renew.quiet = None;
        let (post, dir) = (self.post.clone(), self.home.data.join("update"));
        self.rt.spawn_blocking(move || {
            // What's asked for may have been replaced by one that's newer still.
            let new = match update::look() {
                Ok(Some(n)) => n,
                _ => new,
            };
            post.send(Msg::Renewed(update::install(&new, &dir, &got, &stop)));
        });
    }

    pub(super) fn renewed(&mut self, r: Result<(), String>) {
        match r {
            Ok(()) => {
                self.renew.step = Step::Ready;
                // They said "Update" just now, so there's nothing left to ask,
                // unless it would get in their way.
                let busy = match &self.screen {
                    Screen::Main(f) => f.busy(),
                    _ => true,
                };
                let window = self.window.lock().clone();
                let typing = window.as_ref().is_some_and(|c| c.egui_wants_keyboard_input());
                let opening = self.shelf.as_ref().is_some_and(|s| !s.coming.is_empty());
                // With a passcode, nothing would go on until it's entered.
                let playing = self.music.as_ref().is_some_and(super::music::Music::is_playing);
                if !busy && !typing && !opening && !playing && !self.has_passcode() {
                    self.start_again();
                }
            }
            // Called off.
            Err(e) if e.is_empty() => self.renew.step = Step::There,
            Err(e) => self.renew.step = Step::Failed(e),
        }
    }

    fn start_again(&mut self) {
        let window = self.window.lock().clone();
        crate::single::restart(window.is_none());
        self.renew.restart = true;
        if let Some(c) = window {
            self.quit(&c);
        }
    }

    /// The card at the bottom of the left side. Returns where it begins, and
    /// whether they want to know what's new.
    pub(super) fn draw_update(&mut self, ui: &mut Ui, side: Rect) -> (f32, bool) {
        let t = self.t;
        if self.renew.quiet.is_some_and(|q| Instant::now() < q) {
            return (side.bottom(), false);
        }
        let Some(new) = &self.renew.new else { return (side.bottom(), false) };
        let (head, words): (&str, String) = match &self.renew.step {
            Step::No => return (side.bottom(), false),
            Step::There => ("Update available", format!("Version {}, {}", new.version, show::size(new.size))),
            Step::Getting(got, _) if got.load(Relaxed) >= new.size => ("Updating", "Putting it in place…".into()),
            Step::Getting(got, _) => ("Updating", show::part_of(got.load(Relaxed), new.size)),
            Step::Ready => ("Update ready", if self.has_passcode() { "It'll ask for your passcode.".into() } else { "Restart to use it.".into() }),
            Step::Failed(why) => ("The update didn't work", why.clone()),
        };
        let w = side.width() - 16.0;
        let g = para(ui.painter(), pos2(-9000.0, -9000.0), &words, 12.0, W::N, t.sub, w - 24.0).height().min(66.0);
        let getting = matches!(self.renew.step, Step::Getting(..));
        let h = 32.0 + g + if getting { 20.0 } else { 46.0 };
        let r = Rect::from_min_size(pos2(side.left() + 8.0, side.bottom() - h - 8.0), vec2(w, h));
        ui.interact(r, EId::unique("update"), Sense::click());
        ui.painter().rect(r, 11.0, mix(t.side, t.accent, if t.dark { 0.13 } else { 0.10 }), Stroke::new(1.0, mix(t.side, t.accent, 0.35)), StrokeKind::Inside);
        text(ui.painter(), pos2(r.left() + 12.0, r.top() + 18.0), Align2::LEFT_CENTER, head, 13.0, W::M, t.ink, w - 46.0);
        para(&ui.painter().with_clip_rect(r), pos2(r.left() + 12.0, r.top() + 30.0), &words, 12.0, W::N, if matches!(self.renew.step, Step::Failed(_)) { t.warn } else { t.sub }, w - 24.0);
        let x = Rect::from_center_size(pos2(r.right() - 17.0, r.top() + 18.0), vec2(26.0, 26.0));
        if icon_button(ui, &t, x, Ic::Close, if getting { "Stop" } else { "Not now" }, t.sub).clicked() {
            match &self.renew.step {
                Step::Getting(_, stop) => stop.store(true, Relaxed),
                _ => self.renew.quiet = Some(Instant::now() + 24 * HOUR),
            }
        }
        let b = Rect::from_min_max(pos2(r.left() + 10.0, r.bottom() - 40.0), pos2(r.right() - 10.0, r.bottom() - 10.0));
        let (mut get, mut again, mut news) = (false, false, false);
        match &self.renew.step {
            Step::Getting(got, _) => {
                files::bar(ui.painter(), Rect::from_min_size(pos2(r.left() + 12.0, r.bottom() - 13.0), vec2(w - 24.0, 4.0)), got.load(Relaxed) as f32 / new.size.max(1) as f32, &t);
                ui.ctx().request_repaint_after(Duration::from_millis(200));
            }
            Step::Ready => again = button_at(ui, &t, b, "Restart now", Kind::Main, true).clicked(),
            Step::Failed(_) => get = button_at(ui, &t, b, "Try again", Kind::Soft, true).clicked(),
            _ if new.notes.is_empty() => get = button_at(ui, &t, b, "Update", Kind::Main, true).clicked(),
            _ => {
                let (l, k) = (b.with_max_x(b.center().x - 3.0), b.with_min_x(b.center().x + 3.0));
                news = button_at(ui, &t, l, "What's new", Kind::Soft, true).clicked();
                get = button_at(ui, &t, k, "Update", Kind::Main, true).clicked();
            }
        }
        if get {
            self.get_update();
        }
        if again {
            self.start_again();
        }
        (r.top() - 4.0, news)
    }
}

/// What the dialog says, a line each. Returns how high it is.
pub(super) fn notes(ui: &Ui, t: &Th, at: eframe::egui::Pos2, n: &New, w: f32, draw: bool) -> f32 {
    let mut y = 0.0;
    for s in &n.notes {
        let to = if draw { at + vec2(16.0, y) } else { pos2(-9000.0, -9000.0) };
        let g = para(ui.painter(), to, s, 13.0, W::N, t.sub, w - 16.0);
        if draw {
            ui.painter().circle_filled(at + vec2(4.0, y + 9.0), 2.5, t.accent);
        }
        y += g.height() + 7.0;
    }
    y
}
