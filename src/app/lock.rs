//! The passcode: asking for it, and setting it.

use super::theme::*;
use super::widgets::*;
use super::{App, Msg};
use crate::account::{self, Account};
use crate::crypto::RecoveryKey;
use crate::home::Secrets;
use crate::passcode::{self, Lock, Sealed};
use eframe::egui::{self, Align2, Id as EId, Key, Rect, Sense, Ui, pos2, vec2};
use std::time::{Duration, Instant};
use zeroize::{Zeroize, Zeroizing};

/// What the passcode stands in front of.
#[derive(Clone)]
enum Behind {
    /// Just started: the shelf isn't open yet.
    Sealed(Sealed),
    /// It's open and goes on with its work.
    Running(Box<Secrets>),
}

impl Behind {
    fn by_code(&self, code: &str) -> Option<Secrets> {
        match self {
            Behind::Sealed(s) => s.open(code),
            Behind::Running(s) => s.lock.as_ref().is_some_and(|l| l.fits(code)).then(|| (**s).clone()),
        }
    }
    fn by_key(&self, k: &RecoveryKey) -> Option<Secrets> {
        match self {
            Behind::Sealed(s) => s.open_by_key(k),
            Behind::Running(s) => (s.key == k.bytes()).then(|| Secrets { lock: None, ..(**s).clone() }),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Way {
    Code,
    LogIn,
    Key,
}

/// In front of everything until it's opened.
pub struct Locked {
    behind: Behind,
    way: Way,
    code: String,
    name: String,
    pass: String,
    key: String,
    fresh: bool,
    busy: bool,
    problem: Option<String>,
    wrong: u32,
    /// No more tries until then.
    until: Option<Instant>,
}

impl Drop for Locked {
    fn drop(&mut self) {
        for s in [&mut self.code, &mut self.pass, &mut self.key] {
            s.zeroize();
        }
    }
}

/// After this many wrong passcodes in a row, each one costs a wait.
const TRIES: u32 = 5;
const PAUSE: Duration = Duration::from_secs(30);

impl Locked {
    fn new(behind: Behind, name: String) -> Locked {
        Locked { behind, way: Way::Code, code: String::new(), name, pass: String::new(), key: String::new(), fresh: true, busy: false, problem: None, wrong: 0, until: None }
    }
    pub fn at_start(s: Sealed) -> Locked {
        Locked::new(Behind::Sealed(s), String::new())
    }
    pub fn running(s: &Secrets) -> Locked {
        Locked::new(Behind::Running(Box::new(s.clone())), s.account.as_ref().map(|a| a.name.clone()).unwrap_or_default())
    }

    pub fn failed(&mut self, why: String) {
        self.busy = false;
        self.fresh = true;
        self.problem = Some(why);
        if self.way == Way::Code {
            self.code.zeroize();
            self.wrong += 1;
            if self.wrong >= TRIES {
                self.until = Some(Instant::now() + PAUSE);
            }
        }
    }

    fn go(&mut self, app: &App) {
        let (way, behind, post) = (self.way, self.behind.clone(), app.post.clone());
        let code = Zeroizing::new(if way == Way::Code { self.code.clone() } else { self.pass.clone() });
        let mut name = String::new();
        let mut key = None;
        match way {
            Way::Code => {}
            Way::LogIn => match account::good_name(&self.name) {
                Ok(n) => name = n,
                Err(e) => return self.problem = Some(e.into()),
            },
            Way::Key => match RecoveryKey::parse(&self.key) {
                Some(k) => key = Some(k),
                None => return self.problem = Some("There's a mistake in the recovery key. It has 28 letters and digits.".into()),
            },
        }
        self.busy = true;
        self.problem = None;
        app.rt.spawn_blocking(move || {
            let r = match (way, key) {
                (Way::Code, _) => behind.by_code(&code).ok_or_else(|| "That's not the passcode.".to_string()),
                (Way::Key, Some(k)) => behind.by_key(&k).ok_or_else(|| "This is the recovery key of another shelf.".into()),
                _ => Account::log_in(&name, &code)
                    .map_err(|e| e.to_string())
                    .and_then(|(_, s)| s.recovery().ok().and_then(|k| behind.by_key(&k)).ok_or_else(|| "This account opens another shelf, not the one on this PC.".into())),
            };
            post.send(Msg::Unlocked(r.map(Box::new)));
        });
    }

    pub fn draw(&mut self, app: &App, ui: &mut Ui, full: Rect) {
        let t = app.t;
        let w = 300.0;
        let c = full.center();
        let x = c.x - w / 2.0;
        let y0 = (c.y - 170.0).max(full.top() + 16.0);
        super::logo(ui, Rect::from_center_size(pos2(c.x, y0 + 32.0), vec2(64.0, 64.0)));
        let mid = |ui: &Ui, y: f32, s: &str, size: f32, w: W, ink| text(ui.painter(), pos2(c.x, y), Align2::CENTER_CENTER, s, size, w, ink, 460.0);
        let title = match self.way {
            Way::Code => "Enter your passcode",
            Way::LogIn => "Log in again",
            Way::Key => "Enter your recovery key",
        };
        mid(ui, y0 + 88.0, title, 18.0, W::B, t.ink);
        let mut y = y0 + 110.0;
        if self.way != Way::Code {
            mid(ui, y, "This takes the passcode off. You can set a new one.", 13.0, W::N, t.sub);
            y += 18.0;
        }
        let wait = self.until.map(|u| u.saturating_duration_since(Instant::now())).filter(|d| !d.is_zero());
        let mut fields = vec![];
        let mut put = |ui: &mut Ui, hint: &str, s: &mut String, secret: bool| {
            let q = field(ui, &t, Rect::from_min_size(pos2(x, y), vec2(w, 38.0)), EId::unique(("lock", hint)), s, Field { hint, secret, ..Default::default() });
            named(&q, hint);
            y += 46.0;
            fields.push(q);
        };
        match self.way {
            Way::Code => put(ui, "Passcode", &mut self.code, true),
            Way::LogIn => {
                put(ui, "Username", &mut self.name, false);
                put(ui, "Password", &mut self.pass, true);
            }
            Way::Key => put(ui, "XXXX-XXXX-XXXX-XXXX-XXXX-XXXX-XXXX", &mut self.key, false),
        }
        if self.fresh && !self.busy {
            self.fresh = false;
            // The name may be known already.
            let n = (self.way == Way::LogIn && !self.name.is_empty()) as usize;
            fields[n].request_focus();
        }
        if fields.iter().any(|q| q.changed()) {
            self.problem = None;
        }
        let enter = fields.iter().any(|q| q.lost_focus()) && ui.input(|i| i.key_pressed(Key::Enter));
        // Only now: a field that has the focus again hasn't lost it.
        if self.way == Way::Code && !self.busy && ui.ctx().memory(|m| m.focused().is_none()) {
            fields[0].request_focus();
        }
        let full_in = match self.way {
            Way::Code => !self.code.is_empty(),
            Way::LogIn => !self.name.trim().is_empty() && !self.pass.is_empty(),
            Way::Key => !self.key.trim().is_empty(),
        };
        let can = full_in && !self.busy && (self.way != Way::Code || wait.is_none());
        let label = if self.busy { "One moment…" } else if self.way == Way::LogIn { "Log in" } else { "Open" };
        if (button_at(ui, &t, Rect::from_min_size(pos2(x, y), vec2(w, 38.0)), label, Kind::Main, can).clicked() || enter) && can {
            self.go(app);
        } else if enter {
            self.fresh = true;
        }
        y += 50.0;
        if let (Way::Code, Some(d)) = (self.way, wait) {
            mid(ui, y, &format!("Too many wrong tries. Wait {} seconds.", d.as_secs() + 1), 13.0, W::N, t.danger);
            ui.ctx().request_repaint_after(Duration::from_millis(500));
        } else if let Some(p) = &self.problem {
            y += para(ui.painter(), pos2(x, y - 9.0), p, 13.0, W::N, t.danger, w).height() - 17.0;
        }
        y += 14.0;
        let mut link = |ui: &mut Ui, label: &str, to: Way, me: &mut Locked| {
            let b = Rect::from_center_size(pos2(c.x, y + 14.0), vec2(wide(ui, label), 28.0));
            if button_at(ui, &t, b, label, Kind::Link, !me.busy).clicked() {
                (me.way, me.fresh, me.problem) = (to, true, None);
            }
            y += 30.0;
        };
        match self.way {
            Way::Code => {
                if account::there() {
                    link(ui, "Forgot it? Log in again", Way::LogIn, self);
                }
                link(ui, if account::there() { "Use the recovery key" } else { "Forgot it? Use the recovery key" }, Way::Key, self);
            }
            _ => link(ui, "Back to the passcode", Way::Code, self),
        }
    }
}

// ---- setting it ----

#[derive(Clone, Copy, PartialEq, Eq)]
enum Doing {
    Set,
    Change,
    Off,
}

/// Setting, changing or taking off the passcode, as a dialog.
pub struct Form {
    doing: Doing,
    /// As high as what was in it the last time.
    pub tall: f32,
    now: String,
    new: String,
    again: String,
    fresh: bool,
    pub busy: bool,
    pub problem: Option<String>,
}

impl Drop for Form {
    fn drop(&mut self) {
        for s in [&mut self.now, &mut self.new, &mut self.again] {
            s.zeroize();
        }
    }
}

/// What became of the dialog.
pub enum After {
    Stay,
    Close,
    /// To the account first.
    SignUp,
}

impl Form {
    pub fn new(is_set: bool) -> Form {
        Form { doing: if is_set { Doing::Change } else { Doing::Set }, tall: 360.0, now: String::new(), new: String::new(), again: String::new(), fresh: true, busy: false, problem: None }
    }

    fn go(&mut self, app: &App) {
        let Some(s) = &app.shelf else { return };
        if self.doing != Doing::Off {
            if let Err(e) = passcode::good(&self.new) {
                return self.problem = Some(e.into());
            }
            if self.new != self.again {
                return self.problem = Some("The two aren't the same.".into());
            }
        }
        self.busy = true;
        self.problem = None;
        let (doing, secrets, home, post) = (self.doing, s.secrets.clone(), app.home.clone(), app.post.clone());
        let (now, new) = (Zeroizing::new(self.now.clone()), Zeroizing::new(self.new.clone()));
        app.rt.spawn(async move {
            let slow = tokio::task::spawn_blocking(move || {
                if let (Doing::Change | Doing::Off, Some(l)) = (doing, &secrets.lock)
                    && !l.fits(&now)
                {
                    return None;
                }
                Some(Secrets { lock: (doing != Doing::Off).then(|| Lock::new(&new)), ..secrets })
            });
            let r = match slow.await {
                Ok(Some(s)) => match home.keep_secrets(&s).await {
                    Ok(_) => Ok(s.lock),
                    Err(e) => Err(format!("It couldn't be saved: {e}")),
                },
                Ok(None) => Err("That's not the passcode.".into()),
                Err(_) => Err("Something went wrong. Try again.".into()),
            };
            post.send(Msg::Passcode(r));
        });
    }

    pub fn draw(&mut self, app: &App, ui: &mut Ui, r: Rect, enter: bool) -> After {
        let t = app.t;
        let c = r.shrink(20.0);
        if self.doing == Doing::Set {
            text(ui.painter(), c.min + vec2(0.0, 9.0), Align2::LEFT_CENTER, "Set a passcode", 16.0, W::B, t.ink, c.width());
        } else {
            let mut x = c.left() - 6.0;
            for (d, name) in [(Doing::Change, "Change passcode"), (Doing::Off, "Turn it off")] {
                let b = Rect::from_min_size(pos2(x, r.top() + 14.0), vec2(wide(ui, name) - 2.0, 32.0));
                let q = ui.interact(b, EId::unique(("passcode tab", name)), Sense::click());
                named(&q, name);
                let on = self.doing == d;
                if on || q.hovered() {
                    ui.painter().rect_filled(b, 9.0, if on { mix(t.side, t.accent, 0.16) } else { t.soft });
                }
                text(ui.painter(), b.center(), Align2::CENTER_CENTER, name, 13.5, W::M, if on { t.link } else { t.sub }, b.width());
                if q.clicked() && !on && !self.busy {
                    (self.doing, self.problem, self.fresh) = (d, None, true);
                }
                x = b.right() + 2.0;
            }
        }
        let mut y = r.top() + if self.doing == Doing::Set { 48.0 } else { 58.0 };
        let mut after = After::Stay;
        if self.doing == Doing::Set {
            let s = "Asked for when Teleshelf starts and after a while without use. Until then the folder is closed, and after a restart uploads and synced folders wait.\nCopies kept on this PC for speed aren't encrypted, so it doesn't protect them from someone who gets at the disk.";
            y += para(ui.painter(), pos2(c.left(), y), s, 12.5, W::N, t.sub, c.width()).height() + 10.0;
            match app.account() {
                Some(n) => {
                    y += para(ui.painter(), pos2(c.left(), y), &format!("If you forget it, log in again as {n}. That takes it off."), 12.5, W::M, t.ink, c.width()).height() + 12.0;
                }
                None => {
                    // How high it gets is known once the words are laid out.
                    let under = ui.painter().add(egui::Shape::Noop);
                    let words = "You have no account. If you forget the passcode, only your recovery key gets you back in, so make sure you have it somewhere outside this PC.";
                    let g = para(ui.painter(), pos2(c.left() + 34.0, y + 8.0), words, 12.5, W::N, t.ink, c.width() - 44.0);
                    let mut h = g.height() + 16.0;
                    icon(ui.painter(), Ic::Warn, pos2(c.left() + 18.0, y + 17.0), 17.0, t.warn);
                    if account::there() {
                        let label = "Sign up first";
                        if button_at(ui, &t, Rect::from_min_size(pos2(c.left() + 22.0, y + h - 6.0), vec2(wide(ui, label), 28.0)), label, Kind::Link, !self.busy).clicked() {
                            after = After::SignUp;
                        }
                        h += 26.0;
                    }
                    let b = Rect::from_min_size(pos2(c.left(), y), vec2(c.width(), h));
                    ui.painter().set(under, egui::Shape::rect_filled(b, 9.0, t.warn.gamma_multiply(0.13)));
                    y += h + 12.0;
                }
            }
        }
        let mut first = None;
        let mut last = None;
        let mut put = |ui: &mut Ui, label: &str, s: &mut String| {
            text(ui.painter(), pos2(c.left() + 2.0, y + 8.0), Align2::LEFT_CENTER, label, 12.5, W::M, t.sub, c.width());
            let q = field(ui, &t, Rect::from_min_size(pos2(c.left(), y + 18.0), vec2(c.width(), 34.0)), EId::unique(("passcode", label)), s, Field { secret: true, ..Default::default() });
            named(&q, label);
            first.get_or_insert(q.id);
            last = Some(q.id);
            y += 57.0;
        };
        if self.doing != Doing::Set {
            put(ui, "Passcode now", &mut self.now);
        }
        if self.doing != Doing::Off {
            put(ui, if self.doing == Doing::Set { "Passcode" } else { "New passcode" }, &mut self.new);
            put(ui, "The same again", &mut self.again);
        }
        if self.fresh && let Some(id) = first {
            self.fresh = false;
            ui.ctx().memory_mut(|m| m.request_focus(id));
        }
        if self.problem.is_some() && !self.busy && ui.ctx().memory(|m| m.focused().is_none()) && let Some(id) = last {
            ui.ctx().memory_mut(|m| m.request_focus(id));
        }
        if let Some(p) = &self.problem {
            text(ui.painter(), pos2(c.left(), y + 4.0), Align2::LEFT_CENTER, p, 12.5, W::N, t.danger, c.width());
        }
        // Room for a line in red, then the buttons.
        let tall = y + 14.0 + 34.0 + 20.0 - r.top();
        if (tall - self.tall).abs() > 0.5 {
            self.tall = tall;
            ui.ctx().request_repaint();
        }
        let label = match self.doing {
            _ if self.busy => "One moment…",
            Doing::Set if app.account().is_none() => "Set it anyway",
            Doing::Set => "Set it",
            Doing::Change => "Change it",
            Doing::Off => "Turn it off",
        };
        let good = !self.busy && (self.doing == Doing::Set || !self.now.is_empty()) && (self.doing == Doing::Off || !self.new.is_empty() && !self.again.is_empty());
        let w = wide(ui, label).max(90.0);
        let a = Rect::from_min_size(pos2(c.right() - w, c.bottom() - 34.0), vec2(w, 34.0));
        let x = wide(ui, "Cancel");
        if button_at(ui, &t, Rect::from_min_size(pos2(a.left() - 8.0 - x, a.top()), vec2(x, 34.0)), "Cancel", Kind::Link, true).clicked() {
            after = After::Close;
        }
        if (button_at(ui, &t, a, label, Kind::Main, good).clicked() || enter) && good {
            self.go(app);
        }
        after
    }
}
