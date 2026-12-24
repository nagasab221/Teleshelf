//! Files that another program is to open, on their way here. Most programs
//! stand still while they wait for a file, so they only get it once it's whole.

use super::theme::*;
use super::widgets::*;
use super::{App, Msg, clip, files, open_outside, show};
use crate::engine::Meter;
use crate::media::{Kind as Sort, kind};
use crate::model::Id;
use eframe::egui::{self, Align2, Color32, Id as EId, Order, Rect, Stroke, StrokeKind, Ui, pos2, vec2};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::time::{Duration, Instant};

/// What a file was wanted for.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Then {
    Open,
    Copy,
    Wallpaper,
}

pub struct Coming {
    id: Id,
    then: Then,
    name: String,
    size: u64,
    began: Instant,
    got: Arc<(AtomicU64, Meter)>,
    /// The speed that's shown, and since when.
    pace: Option<(Instant, u64)>,
    problem: Option<String>,
    task: tokio::task::AbortHandle,
}

impl Drop for Coming {
    fn drop(&mut self) {
        self.task.abort();
    }
}

const TALL: f32 = 62.0;
/// Nothing is shown of files that are here in no time.
const SOON: Duration = Duration::from_millis(250);

impl App {
    /// Opens a file with its program, once all of it is here.
    pub fn open_file(&mut self, id: Id) {
        self.bring(id, Then::Open);
    }

    /// Gets all of a file, and does something with it.
    pub(super) fn bring(&mut self, id: Id, then: Then) {
        let Some(s) = &mut self.shelf else { return };
        if s.engine.is_here(id) {
            return self.go_on(id, then);
        }
        if let Some(c) = s.coming.iter_mut().find(|c| c.id == id && c.problem.is_none()) {
            // What was asked for last.
            c.then = then;
            return;
        }
        s.coming.retain(|c| c.id != id);
        let e = s.engine.clone();
        let Some(name) = e.look(|ix| ix.get(id).map(|i| i.name.clone())) else { return };
        let (held, size) = (e.cached(id), e.size(id));
        let got = Arc::new((AtomicU64::new(held), Meter::default()));
        let (post, told, engine) = (self.post.clone(), got.clone(), e.clone());
        let task = self.rt.spawn(async move {
            let r = engine
                .bring(id, |n| {
                    told.0.fetch_add(n as u64, Relaxed);
                    told.1.add(n);
                    post.wake();
                })
                .await;
            post.send(Msg::Here(id, r.map_err(|e| e.to_string())));
        });
        s.coming.push(Coming { id, then, name, size, began: Instant::now(), got, pace: None, problem: None, task: task.abort_handle() });
    }

    fn go_on(&mut self, id: Id, then: Then) {
        match then {
            Then::Open => self.open_now(id),
            Then::Copy => self.copy_picture(id),
            Then::Wallpaper => self.set_wallpaper(id),
        }
    }

    /// Puts a picture on the clipboard, and the file it is.
    fn copy_picture(&mut self, id: Id) {
        let Some(s) = &self.shelf else { return };
        let (e, post, there) = (s.engine.clone(), self.post.clone(), self.in_folder(&[id]));
        self.rt.spawn(async move {
            let r = match e.whole(id).await {
                Ok(b) => tokio::task::spawn_blocking(move || {
                    let p = clip::as_png(b).ok_or("This picture can't be read.")?;
                    let file = e.original(id).or(there.into_iter().next().flatten());
                    clip::put(file.as_slice(), Some(p))
                })
                .await
                .unwrap_or_else(|_| Err("This picture can't be read.".into())),
                Err(why) => Err(why.to_string()),
            };
            post.send(Msg::Say(r.map_or_else(|why| why, |_| "Picture copied".into())));
        });
        // Large ones take a moment.
        self.say("Copying the picture…");
    }

    /// Where files are in the folder, or in the hidden one.
    fn in_folder(&self, ids: &[Id]) -> Vec<Option<PathBuf>> {
        let Some(s) = &self.shelf else { return vec![] };
        let at = s.mount.as_ref().map(|m| m.at().to_path_buf());
        s.engine.look(|ix| ids.iter().map(|id| Some(at.as_ref()?.join(ix.path(*id)))).collect())
    }

    /// Puts files on the clipboard, for file managers and the like.
    pub(super) fn copy_files(&mut self, ids: Vec<Id>) {
        let Some(s) = &self.shelf else { return };
        let (e, post, there) = (s.engine.clone(), self.post.clone(), self.in_folder(&ids));
        self.rt.spawn_blocking(move || {
            let l: Vec<PathBuf> = ids.iter().zip(there).filter_map(|(id, there)| e.original(*id).or(there)).collect();
            let n = l.len();
            let r = if n == 0 { Err("That can't be copied right now.".into()) } else { clip::put(&l, None) };
            post.send(Msg::Say(r.map_or_else(|why| why, |_| if n == 1 { "Copied. Paste it in your file manager.".into() } else { format!("{n} copied. Paste them in your file manager.") })));
        });
    }

    /// Adds what's on the clipboard to a folder.
    pub(super) fn paste(&mut self, to: Id) {
        let Some(s) = &self.shelf else { return };
        let (e, post) = (s.engine.clone(), self.post.clone());
        let ours: Vec<PathBuf> = s.mount.as_ref().map(|m| m.at().to_path_buf()).into_iter().chain([self.home.hidden_folder()]).collect();
        self.rt.spawn_blocking(move || match clip::get() {
            clip::Got::Files(l) => {
                let l: Vec<PathBuf> = l.into_iter().filter(|p| !ours.iter().any(|o| p.starts_with(o))).collect();
                if l.is_empty() {
                    return post.send(Msg::Say("That's on the shelf already. “Move to…” puts it somewhere else.".into()));
                }
                post.send(Msg::Picked(to, l));
            }
            clip::Got::Picture(b, end) => {
                let name = format!("Screenshot {}.{end}", show::stamp(crate::model::now()));
                post.send(Msg::Say(match e.add_bytes(to, &name, &b) {
                    Ok(_) => "Picture added".into(),
                    Err(why) => format!("The picture couldn't be added: {why}"),
                }));
            }
            clip::Got::Nothing => post.send(Msg::Say("There's nothing to paste. Copy files or a picture first.".into())),
        });
    }

    fn set_wallpaper(&mut self, id: Id) {
        let Some(s) = &self.shelf else { return };
        let Some((name, sid)) = s.engine.look(|ix| ix.get(id).map(|i| i.name.clone())).zip(s.engine.content(id).map(|c| c.sid)) else { return };
        let (e, post, dir) = (s.engine.clone(), self.post.clone(), self.home.data.join("wallpaper"));
        self.rt.spawn(async move {
            let b = match e.whole(id).await {
                Ok(b) => b,
                Err(why) => return post.send(Msg::Say(why.to_string())),
            };
            let r = tokio::task::spawn_blocking(move || {
                // A copy of its own, as the desktop needs it at any time. Under
                // a new name each time, or the desktop thinks nothing changed.
                let end = name.rsplit_once('.').map(|n| n.1.to_lowercase()).filter(|e| ["jpg", "jpeg", "png", "webp"].contains(&e.as_str()));
                let (b, end) = match end {
                    Some(end) => (b, end),
                    None => (clip::as_png(b).ok_or("This picture can't be read.")?, "png".into()),
                };
                let at = dir.join(format!("{}.{end}", sid.hex()));
                std::fs::create_dir_all(&dir).and_then(|_| std::fs::write(&at, b)).map_err(|_| "There's no room to save the picture.")?;
                crate::wallpaper::set(&at)?;
                for f in std::fs::read_dir(&dir).into_iter().flatten().flatten().filter(|f| f.path() != at) {
                    let _ = std::fs::remove_file(f.path());
                }
                Ok::<_, &str>(())
            })
            .await
            .unwrap_or(Err("This picture can't be read."));
            post.send(Msg::Say(r.map_or_else(|why| why.into(), |_| "It's your wallpaper now".into())));
        });
    }

    /// Straight away, whether all of it is here or not.
    fn open_now(&mut self, id: Id) {
        let Some(s) = &self.shelf else { return };
        match &s.mount {
            Some(m) => open_outside(m.at().join(s.engine.look(|ix| ix.path(id)))),
            None => self.open_later(id),
        }
    }

    pub(super) fn is_here(&mut self, id: Id, r: Result<(), String>) {
        let Some(s) = &mut self.shelf else { return };
        // Not if it was called off in the meantime.
        let Some(n) = s.coming.iter().position(|c| c.id == id) else { return };
        if let Err(why) = r {
            let mut c = why.chars();
            s.coming[n].problem = Some(c.next().map_or(String::new(), |f| f.to_uppercase().chain(c).collect()));
            return;
        }
        let Coming { name, then, .. } = &mut s.coming.remove(n);
        let (name, then) = (std::mem::take(name), *then);
        if s.engine.look(|ix| ix.get(id).is_none() || ix.in_trash(id)) {
            return self.say(format!("{name} isn't on the shelf any more"));
        }
        self.go_on(id, then);
    }

    /// How far they are, at the bottom. Returns how much room that takes.
    pub(super) fn draw_coming(&mut self, ui: &mut Ui, full: Rect) -> f32 {
        let t = self.t;
        let Some(s) = &mut self.shelf else { return 0.0 };
        if s.coming.is_empty() {
            return 0.0;
        }
        let offline = s.engine.remote.status().borrow().offline;
        let w = (full.width() - 32.0).min(400.0);
        let mut bottom = full.bottom() - 62.0;
        let (mut stop, mut again, mut now) = (None, None, None);
        ui.ctx().request_repaint_after(SOON);
        egui::Area::new(EId::unique("coming")).order(Order::Tooltip).fixed_pos(pos2(0.0, 0.0)).show(ui.ctx(), |ui| {
            for c in s.coming.iter_mut().filter(|c| c.began.elapsed() >= SOON || c.problem.is_some()).take(3) {
                let r = Rect::from_min_size(pos2(full.center().x - w / 2.0, bottom - TALL), vec2(w, TALL));
                bottom = r.top() - 8.0;
                ui.interact(r, EId::unique(("coming", c.id)), egui::Sense::click());
                ui.painter().add(egui::Shadow { offset: [0, 3], blur: 16, spread: 0, color: Color32::from_black_alpha(90) }.as_shape(r, 11));
                ui.painter().rect(r, 11.0, t.menu, Stroke::new(1.0, t.line), StrokeKind::Inside);
                let sort = kind(&c.name);
                disc(ui.painter(), pos2(r.left() + 30.0, r.center().y), 36.0, show::kind_colour(sort), show::kind_icon(sort));
                let mut right = r.right() - 8.0;
                let mut place = |w: f32| {
                    right -= w;
                    Rect::from_min_size(pos2(right, r.center().y - 16.0), vec2(w, 32.0))
                };
                if icon_button(ui, &t, place(32.0), Ic::Close, "Stop", t.sub).clicked() {
                    stop = Some(c.id);
                }
                if c.problem.is_some() {
                    if icon_button(ui, &t, place(32.0), Ic::Retry, "Try again", t.sub).clicked() {
                        again = Some(c.id);
                    }
                } else if c.then == Then::Open && matches!(sort, Sort::Video | Sort::Sound) {
                    // Players can begin with what's there.
                    let b = place(wide(ui, "Play now"));
                    if button_at(ui, &t, b, "Play now", Kind::Link, true).clicked() {
                        now = Some(c.id);
                    }
                }
                let left = r.left() + 58.0;
                let room = right - left - 8.0;
                let p = ui.painter();
                let got = c.got.0.load(Relaxed).min(c.size);
                if c.pace.is_none_or(|p| p.0.elapsed() > Duration::from_secs(2)) {
                    c.pace = Some((Instant::now(), c.got.1.speed()));
                }
                let speed = c.pace.map_or(0, |p| show::about(p.1 as f64));
                let (words, ink) = match &c.problem {
                    Some(why) => (why.clone(), t.warn),
                    None if offline => (format!("{}, waiting for a connection", show::part_of(got, c.size)), t.warn),
                    None if speed > 1000 => (format!("{}, {}/s", show::part_of(got, c.size), show::size(speed)), t.sub),
                    None if got == 0 => (format!("{}, starting", show::size(c.size)), t.sub),
                    None => (show::part_of(got, c.size), t.sub),
                };
                let head = if c.problem.is_some() { format!("Couldn't get {}", c.name) } else { format!("{} {}", if c.then == Then::Open { "Opening" } else { "Getting" }, c.name) };
                text(p, pos2(left, r.top() + 17.0), Align2::LEFT_CENTER, &head, 13.0, W::M, t.ink, room);
                text(p, pos2(left, r.top() + 34.0), Align2::LEFT_CENTER, &words, 12.0, W::N, ink, room);
                if c.problem.is_none() {
                    files::bar(p, Rect::from_min_size(pos2(left, r.bottom() - 14.0), vec2(room, 4.0)), got as f32 / c.size.max(1) as f32, &t);
                }
            }
        });
        if let Some(id) = stop.or(now) {
            s.coming.retain(|c| c.id != id);
        }
        if let Some(id) = again {
            let then = s.coming.iter().find(|c| c.id == id).map_or(Then::Open, |c| c.then);
            self.bring(id, then);
        }
        if let Some(id) = now {
            self.open_now(id);
        }
        full.bottom() - 62.0 - bottom
    }
}
