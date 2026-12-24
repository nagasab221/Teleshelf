//! The settings.

use super::dialogs::Dialog;
use super::theme::*;
use super::widgets::*;
use super::{App, Msg, nice, show};
use crate::home::Look;
use crate::engine::Engine;
use crate::model::Id;
use eframe::egui::{self, Align2, Id as EId, Rect, Stroke, Ui, pos2, vec2};
use std::sync::Arc;
use std::time::Instant;

#[derive(Default)]
pub struct Prefs {
    checking: bool,
    result: Option<String>,
    unlocking: bool,
    parts: Option<String>,
    size: Option<(Instant, u64)>,
    up: Option<String>,
    down: Option<String>,
    cache: Option<String>,
}

const WIDTH: f32 = 620.0;

/// A card with lines in it.
struct Card<'a> {
    ui: &'a mut Ui,
    t: Th,
    r: Rect,
    y: f32,
}

impl Card<'_> {
    /// A line: words on the left, room for something on the right.
    fn line(&mut self, name: &str, about: &str) -> Rect {
        let (ui, t) = (&mut self.ui, self.t);
        let x = self.r.left() + 16.0;
        let w = self.r.width() - 32.0 - 190.0;
        let mut h = 44.0;
        let mut tall = 0.0;
        if !about.is_empty() {
            let mut job = egui::text::LayoutJob::simple(about.into(), font(12.0, W::N), t.sub, w);
            job.sections[0].format.line_height = Some(16.0);
            let g = ui.painter().layout_job(job);
            tall = g.size().y;
            h = 36.0 + tall;
            ui.painter().galley(pos2(x, self.y + 28.0), g, t.sub);
        }
        let cy = if tall > 0.0 { self.y + 18.0 } else { self.y + h / 2.0 };
        text(ui.painter(), pos2(x, cy), Align2::LEFT_CENTER, name, 13.5, W::M, t.ink, w);
        let r = Rect::from_min_size(pos2(self.r.left(), self.y), vec2(self.r.width(), h));
        self.y += h;
        r
    }
    fn rule(&mut self) {
        self.ui.painter().hline(self.r.x_range().shrink(16.0), self.y, Stroke::new(1.0, self.t.line));
    }
    fn button(&mut self, r: Rect, label: &str, kind: Kind) -> bool {
        let w = wide(self.ui, label);
        button_at(self.ui, &self.t, Rect::from_min_size(pos2(r.right() - 16.0 - w, r.center().y - 15.0), vec2(w, 30.0)), label, kind, true).clicked()
    }
    fn choice<T: PartialEq + Copy>(&mut self, r: Rect, name: &str, all: &[(T, &str)], now: &mut T) -> bool {
        let t = self.t;
        let ws: Vec<f32> = all.iter().map(|a| wide(self.ui, a.1) - 6.0).collect();
        let mut x = r.right() - 16.0 - ws.iter().sum::<f32>();
        let whole = Rect::from_min_max(pos2(x, r.center().y - 15.0), pos2(r.right() - 16.0, r.center().y + 15.0));
        self.ui.painter().rect_filled(whole, 9.0, t.soft);
        let mut hit = false;
        for ((v, label), w) in all.iter().zip(ws) {
            let b = Rect::from_min_size(pos2(x, whole.top()), vec2(w, 30.0));
            let q = self.ui.interact(b, EId::unique(("choice", name, *label)), egui::Sense::click());
            let on = v == now;
            if on {
                self.ui.painter().rect_filled(b.shrink(2.0), 7.0, t.button);
            }
            text(self.ui.painter(), b.center(), Align2::CENTER_CENTER, label, 12.5, W::M, if on { Th::ON } else if q.hovered() { t.ink } else { t.sub }, w);
            named(&q, label);
            if q.hovered() {
                self.ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            }
            if q.clicked() && !on {
                *now = *v;
                hit = true;
            }
            x += w;
        }
        hit
    }
    /// A number with its unit. Returns it once it's been put in.
    fn number(&mut self, r: Rect, name: &str, unit: &str, now: f64, edit: &mut Option<String>) -> Option<f64> {
        let t = self.t;
        let u = line(self.ui.painter(), unit, 13.0, W::N, t.sub, 60.0).size().x;
        let b = Rect::from_min_size(pos2(r.right() - 16.0 - u - 8.0 - 76.0, r.center().y - 15.0), vec2(76.0, 30.0));
        text(self.ui.painter(), pos2(r.right() - 16.0, r.center().y), Align2::RIGHT_CENTER, unit, 13.0, W::N, t.sub, 60.0);
        let id = EId::unique(("number", name));
        let mut s = edit.clone().unwrap_or_else(|| if now == 0.0 { String::new() } else { format!("{}", (now * 100.0).round() / 100.0) });
        let bad = !s.trim().is_empty() && s.trim().replace(',', ".").parse::<f64>().is_err();
        let q = field(self.ui, &t, b, id, &mut s, Field { hint: "None", bad, size: 13.0, ..Default::default() });
        if q.changed() {
            *edit = Some(s.clone());
        }
        if q.lost_focus()
            && let Some(s) = edit.take()
        {
            let s = s.trim().replace(',', ".");
            return if s.is_empty() { Some(0.0) } else { s.parse().ok().filter(|n: &f64| *n >= 0.0) };
        }
        None
    }
}

impl Prefs {
    pub fn checked(&mut self, r: Result<Vec<Id>, String>) {
        self.checking = false;
        self.result = Some(match r {
            Ok(l) if l.is_empty() => "Everything is there.".into(),
            Ok(l) => format!("{} missing something in the channel. {}", show::count(l.len(), "file is", "files are"), if l.len() == 1 { "It's in the trash now, or was deleted in Telegram." } else { "Perhaps messages were deleted in Telegram." }),
            Err(e) => e,
        });
    }
    pub fn parts_done(&mut self, s: String) {
        self.unlocking = false;
        self.parts = Some(s);
    }

    pub fn draw(&mut self, app: &mut App, e: &Arc<Engine>, ui: &mut Ui, r: Rect, dialog: &mut Option<Dialog>) {
        let t = app.t;
        ui.painter().rect_filled(r, 0.0, t.page());
        let head = Rect::from_min_size(r.min, vec2(r.width(), 54.0));
        ui.painter().rect_filled(head, 0.0, if t.dark { t.side } else { t.bg });
        ui.painter().hline(r.x_range(), head.bottom(), Stroke::new(1.0, if t.dark { t.rail } else { t.line }));
        text(ui.painter(), pos2(r.left() + 16.0, head.center().y), Align2::LEFT_CENTER, "Settings", 15.0, W::M, t.ink, 300.0);
        let body = Rect::from_min_max(head.left_bottom() + vec2(0.0, 1.0), r.max);
        let mut c = ui.new_child(egui::UiBuilder::new().max_rect(body));
        c.set_clip_rect(body.intersect(ui.clip_rect()));
        egui::ScrollArea::vertical().id_salt("prefs").auto_shrink(false).show(&mut c, |ui| {
            let w = WIDTH.min(body.width() - 32.0);
            let top = ui.min_rect().min;
            let x = top.x + ((body.width() - w) / 2.0).max(16.0);
            let mut y = top.y + 14.0;
            for n in [0, 7, 1, 6, 2, 3, 4, 5] {
                y = self.card(app, e, ui, Rect::from_min_size(pos2(x, y), vec2(w, 10.0)), n, dialog) + 14.0;
            }
            ui.allocate_rect(Rect::from_min_max(top, pos2(top.x + 10.0, y)), egui::Sense::hover());
        });
    }

    fn card(&mut self, app: &mut App, e: &Arc<Engine>, ui: &mut Ui, r: Rect, n: usize, dialog: &mut Option<Dialog>) -> f32 {
        let t = app.t;
        let title = ["Your shelf", "Folder on this PC", "Space and trash", "Speed", "Teleshelf itself", "If all else fails", "Backups", "Passcode"][n];
        text(ui.painter(), pos2(r.left() + 4.0, r.top() + 9.0), Align2::LEFT_CENTER, title, 12.5, W::M, t.sub, r.width());
        // The card goes behind what's drawn next, once its height is known.
        let under = ui.painter().add(egui::Shape::Noop);
        let top = r.top() + 22.0;
        let mut c = Card { ui, t, r, y: top + 3.0 };
        let mut save = false;
        match n {
            0 => {
                let st = e.remote.status().borrow().clone();
                let state = if st.trouble.is_some() { "There's a problem, see below left" } else if st.offline { "No connection" } else if e.is_ready() { "Connected" } else { "Connecting…" };
                let q = c.line(if app.set.channel_title.is_empty() { "Channel" } else { &app.set.channel_title }, &format!("{state}{}", if app.set.bot.is_empty() { String::new() } else { format!(" through @{}", app.set.bot) }));
                if self.checking {
                    text(c.ui.painter(), pos2(q.right() - 16.0, q.center().y), Align2::RIGHT_CENTER, "Checking…", 13.0, W::N, t.sub, 160.0);
                } else if c.button(q, "Check all files", Kind::Soft) {
                    self.checking = true;
                    self.result = None;
                    let (e, post) = (e.clone(), app.post.clone());
                    app.rt.spawn(async move {
                        let r = e.verify(|_, _| {}).await.map_err(|e| e.to_string());
                        post.send(Msg::Checked(r));
                    });
                }
                if let Some(s) = &self.result {
                    let g = para(c.ui.painter(), pos2(r.left() + 16.0, c.y - 2.0), s, 12.5, W::N, t.link, r.width() - 32.0);
                    c.y += g.height() + 8.0;
                }
                if crate::account::there()
                    && let Some(s) = &app.shelf
                {
                    c.rule();
                    let name = s.secrets.account.as_ref().map(|a| a.name.clone());
                    let (about, label) = match &name {
                        Some(n) => (format!("Logged in as {n}. On another device, your username and password open this shelf."), "Manage…"),
                        None => ("None yet. With one, another device only asks for a username and a password.".to_string(), "Sign up or log in…"),
                    };
                    let q = c.line("Account", &about);
                    if c.button(q, label, Kind::Soft) {
                        *dialog = Some(Dialog::account(name));
                    }
                }
                c.rule();
                let q = c.line("Recovery key", "Opens your files on any computer. Keep it somewhere else too.");
                if c.button(q, "Show", Kind::Soft)
                    && let Some(s) = &app.shelf
                {
                    *dialog = Some(Dialog::Key { text: s.secrets.recovery().text() });
                }
                c.rule();
                let user = app.shelf.as_ref().is_some_and(|s| s.secrets.account.is_some());
                let q = c.line(if user { "Log out on this PC" } else { "Remove from this PC" }, if user { "Takes the shelf off it. Your files stay in the channel." } else { "Your files stay in the channel." });
                if c.button(q, if user { "Log out…" } else { "Remove…" }, Kind::Danger) {
                    *dialog = Some(Dialog::Leave);
                }
            }
            1 => {
                let q = c.line("Show the shelf as a folder", "Every program can open and save files there. They're fetched when they're needed.");
                let mut on = app.set.folder_on;
                if switch_at(c.ui, &t, pos2(q.right() - 16.0, q.center().y), "Show the shelf as a folder", &mut on).changed() {
                    app.set.folder_on = on;
                    save = true;
                    app.mount();
                }
                if on {
                    c.rule();
                    let problem = app.shelf.as_ref().and_then(|s| s.mount_problem.clone());
                    let q = c.line(&nice(&app.set.folder), problem.as_deref().unwrap_or(""));
                    if c.button(q, "Change…", Kind::Soft) {
                        let post = app.post.clone();
                        app.rt.spawn(async move {
                            if let Some(f) = rfd::AsyncFileDialog::new().set_title("Where should the Teleshelf folder be?").pick_folder().await {
                                // In the chosen place, not instead of it.
                                let p = f.path();
                                let own = p.file_name().is_some_and(|n| n == "Teleshelf");
                                post.send(Msg::Folder(if own { p.into() } else { p.join("Teleshelf") }));
                            }
                        });
                    }
                }
            }
            2 => {
                if self.size.is_none_or(|s| s.0.elapsed().as_secs() > 5) {
                    self.size = Some((Instant::now(), e.cache_size()));
                }
                let used = self.size.map_or(0, |s| s.1);
                let q = c.line("Room for files on this PC", &format!("{} used now. When it's full, files you haven't opened for longest go first. They stay in the channel.", show::size(used)));
                let was = app.set.limits.cache as f64 / 1e9;
                if let Some(n) = c.number(q, "cache", "GB", was, &mut self.cache) {
                    app.set.limits.cache = ((if n < 1.0 { 1.0 } else { n }) * 1e9) as u64;
                    save = true;
                }
                c.rule();
                let q = c.line("Empty the trash after", "");
                save |= c.choice(q, "trash", &[(7, "7 days"), (30, "30 days"), (90, "90 days"), (0, "Never")], &mut app.set.limits.trash_days);
            }
            3 => {
                let q = c.line("Upload no faster than", "");
                if let Some(n) = c.number(q, "up", "MB/s", app.set.limits.up as f64 / 1e6, &mut self.up) {
                    app.set.limits.up = (n * 1e6) as u64;
                    save = true;
                }
                c.rule();
                let q = c.line("Download no faster than", "");
                if let Some(n) = c.number(q, "down", "MB/s", app.set.limits.down as f64 / 1e6, &mut self.down) {
                    app.set.limits.down = (n * 1e6) as u64;
                    save = true;
                }
            }
            4 => {
                let q = c.line("Guide", "How it works, what to do every day, and what if something breaks.");
                if c.button(q, "Open", Kind::Soft) {
                    *dialog = Some(Dialog::Guide { page: 1 });
                }
                c.rule();
                let q = c.line("Look", "Folders as chats like Telegram, or a tree and cards like a cloud drive.");
                if c.choice(q, "look", &[(Look::Chat, "Chat"), (Look::Cloud, "Cloud")], &mut app.set.look) {
                    save = true;
                }
                c.rule();
                let q = c.line("Colours", "");
                if c.choice(q, "colours", &[(false, "Dark"), (true, "Light")], &mut app.set.light) {
                    app.t = if app.set.light { LIGHT } else { DARK };
                    style(c.ui.ctx(), &app.t);
                    save = true;
                }
                c.rule();
                let q = c.line("Keep running when the window is closed", "Uploads go on and the folder stays. The icon in the panel brings the window back.");
                if switch_at(c.ui, &t, pos2(q.right() - 16.0, q.center().y), "Keep running when closed", &mut app.set.tray).changed() {
                    save = true;
                    app.set_tray();
                }
                c.rule();
                let q = c.line("Start when I log in", "");
                if switch_at(c.ui, &t, pos2(q.right() - 16.0, q.center().y), "Start when I log in", &mut app.set.autostart).changed() {
                    save = true;
                    app.home.set_autostart(app.set.autostart);
                }
            }
            7 => {
                let on = app.has_passcode();
                let q = c.line("Ask for a passcode", if on { "When Teleshelf starts, and when you lock it with Ctrl+L or the lock at the top." } else { "Nobody who uses this PC can open your shelf without it." });
                if c.button(q, if on { "Change…" } else { "Set one…" }, Kind::Soft) {
                    *dialog = Some(Dialog::Passcode(super::lock::Form::new(on)));
                }
                if on {
                    c.rule();
                    let q = c.line("Lock by itself after", "Without using Teleshelf");
                    save |= c.choice(q, "lock", &[(1, "1 min"), (5, "5 min"), (60, "1 hour"), (300, "5 hours"), (0, "Never")], &mut app.set.lock_after);
                }
            }
            6 => {
                let q = c.line("Folders kept on the shelf", "What's new or changed in them goes up by itself. Files you delete here stay on the shelf.");
                if c.button(q, "Add a folder…", Kind::Soft) {
                    let post = app.post.clone();
                    app.rt.spawn(async move {
                        if let Some(f) = rfd::AsyncFileDialog::new().set_title("Which folder should be backed up?").pick_folder().await {
                            post.send(Msg::Backup(f.path().into()));
                        }
                    });
                }
                for b in e.backups() {
                    c.rule();
                    let mut about = match &b.problem {
                        Some(p) => p.clone(),
                        None if !b.looked => "Not looked at yet.".into(),
                        None => show::count(b.files as usize, "file", "files"),
                    };
                    if b.bad > 0 {
                        about += &format!(", {} be read", show::count(b.bad as usize, "can't", "can't"));
                    }
                    let q = c.line(&nice(&b.path), &about);
                    if c.button(q, "Stop", Kind::Soft) {
                        e.stop_backup(&b.path);
                        app.say(format!("{} isn't backed up any more. What's on the shelf stays there.", b.path.file_name().unwrap_or_default().to_string_lossy()));
                    }
                }
                c.rule();
                let q = c.line("Right-click menu in Dolphin", "\"Back up this folder\" for folders, and \"Send to Teleshelf\" for everything.");
                if switch_at(c.ui, &t, pos2(q.right() - 16.0, q.center().y), "Right-click menu in Dolphin", &mut app.set.menu).changed() {
                    save = true;
                    app.home.set_menu(app.set.menu);
                }
            }
            _ => {
                let q = c.line("Unlock parts you downloaded yourself", "If Teleshelf can't reach the channel but you can, download the parts in Telegram and choose them here.");
                if self.unlocking {
                    text(c.ui.painter(), pos2(q.right() - 16.0, q.center().y), Align2::RIGHT_CENTER, "Unlocking…", 13.0, W::N, t.sub, 160.0);
                } else if c.button(q, "Choose parts…", Kind::Soft)
                    && let Some(s) = &app.shelf
                {
                    unlock(&app.rt, app.post.clone(), s.secrets.recovery());
                }
                if let Some(s) = &self.parts {
                    let g = para(c.ui.painter(), pos2(r.left() + 16.0, c.y - 2.0), s, 12.5, W::N, t.link, r.width() - 32.0);
                    c.y += g.height() + 8.0;
                }
                c.rule();
                c.line(&format!("Teleshelf {}", env!("CARGO_PKG_VERSION")), "Not made or approved by Telegram. Its rules don't allow bots as cloud storage, so it may block the bot or the channel. Keep another copy of what you can't lose.");
            }
        }
        let b = Rect::from_min_max(pos2(r.left(), top), pos2(r.right(), c.y + 3.0));
        ui.painter().set(under, egui::epaint::RectShape::new(b, 12.0, if t.dark { t.side } else { t.bg }, Stroke::new(1.0, if t.dark { t.side } else { t.line }), egui::StrokeKind::Inside));
        if save {
            e.set_limits(app.set.limits.clone());
            app.save();
        }
        b.bottom()
    }
}

/// Asks for parts and a place, and puts the files together.
pub fn unlock(rt: &tokio::runtime::Handle, post: super::Post, key: crate::crypto::RecoveryKey) {
    rt.spawn(async move {
        let Some(l) = rfd::AsyncFileDialog::new().set_title("Choose the parts you downloaded").pick_files().await else { return post.send(Msg::Parts("Nothing was chosen.".into())) };
        let Some(to) = rfd::AsyncFileDialog::new().set_title("Where should the files go?").pick_folder().await else { return post.send(Msg::Parts("Nothing was chosen.".into())) };
        let l: Vec<_> = l.into_iter().map(|f| f.path().to_path_buf()).collect();
        let to = to.path().to_path_buf();
        let s = tokio::task::spawn_blocking(move || match crate::parts::unlock(&l, &key, &to) {
            Err(e) => format!("That didn't work: {e}"),
            Ok(u) => {
                let mut s = if u.files.is_empty() { String::new() } else { format!("{} in {}. ", show::count(u.files.len(), "file is now", "files are now"), nice(&to)) };
                for (n, p) in u.missing.iter().take(3) {
                    let p: Vec<String> = p.iter().map(|p| p.to_string()).collect();
                    s += &format!("{n} still needs part {}. ", p.join(", "));
                }
                if !u.damaged.is_empty() {
                    s += &format!("{} damaged. ", show::count(u.damaged.len(), "file is", "files are"));
                }
                if u.foreign > 0 {
                    s += &format!("{} not part of this shelf.", show::count(u.foreign, "of them is", "of them are"));
                }
                s
            }
        })
        .await
        .unwrap_or_default();
        post.send(Msg::Parts(s));
    });
}
