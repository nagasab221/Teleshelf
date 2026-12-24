//! Small questions in the middle of the window.

use super::files::{Act, Files};
use super::theme::*;
use super::widgets::*;
use super::{App, Msg, show};
use crate::engine::Engine;
use crate::model::{Id, Item};
use eframe::egui::{self, Align2, Color32, Id as EId, Key, Modifiers, Rect, Sense, Stroke, StrokeKind, Ui, pos2, vec2};
use std::collections::HashSet;
use std::sync::Arc;
use zeroize::{Zeroize, Zeroizing};

pub enum Dialog {
    /// Also an album, then with what goes into it.
    NewFolder { parent: Id, name: String, fresh: bool, with: Vec<Id> },
    ToAlbum { ids: Vec<Id> },
    Rename { id: Id, name: String, fresh: bool },
    Look { id: Id, name: String, look: (u8, u8) },
    Purge { ids: Vec<Id> },
    MoveTo { ids: Vec<Id>, search: String, at: usize },
    /// Files that are in Telegram already, to be put on the shelf.
    FromTelegram(FromTelegram),
    /// The recovery key, to look at again.
    Key { text: String },
    Leave,
    Account(AccountForm),
    Passcode(super::lock::Form),
    Guide { page: usize },
    /// What's new in the version that's out.
    News,
    /// Whether a folder on the shelf should be kept synced with one here.
    Sync { id: Id, name: String, path: Option<std::path::PathBuf> },
    /// Something that's better asked about first.
    Sure(Sure),
    /// Cutting out the person's own picture.
    Face(super::face::Crop),
}

pub enum Sure {
    /// So many files, this large, from a folder to this computer's trash.
    TrashHere(usize, u64),
    /// To the spare channel of this name, where so many parts are missing.
    ToSpare(String, usize),
    NoSpare(String),
    /// An album with this name.
    NoAlbum(Id, String),
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Doing {
    SignUp,
    LogIn,
    Password,
    Delete,
}

/// Signing up, logging in, or changing an account.
pub struct AccountForm {
    doing: Doing,
    name: String,
    a: String,
    b: String,
    fresh: bool,
    pub busy: bool,
    pub problem: Option<String>,
}

impl Drop for AccountForm {
    fn drop(&mut self) {
        self.a.zeroize();
        self.b.zeroize();
    }
}

impl AccountForm {
    fn go(&mut self, app: &App) {
        use crate::account::{Account, Oops, Shelf, good_name, good_password};
        let Some(s) = &app.shelf else { return };
        let name = match good_name(&self.name) {
            Ok(n) => n,
            Err(e) => return self.problem = Some(e.into()),
        };
        let new = match self.doing {
            Doing::SignUp => Some(&self.a),
            Doing::Password => Some(&self.b),
            _ => None,
        };
        if let Some(Err(e)) = new.map(|p| good_password(&name, p)) {
            return self.problem = Some(e.into());
        }
        if self.doing == Doing::SignUp && self.a != self.b {
            return self.problem = Some("The two passwords aren't the same.".into());
        }
        self.busy = true;
        self.problem = None;
        let mut mine = Shelf::new(&s.secrets, app.set.channel, &app.set.channel_title, app.shared.clone());
        let (doing, now, post) = (self.doing, s.secrets.account.clone(), app.post.clone());
        let (a, b) = (Zeroizing::new(self.a.clone()), Zeroizing::new(self.b.clone()));
        app.rt.spawn_blocking(move || {
            let r = match (doing, now) {
                (Doing::SignUp, _) => Account::sign_up(&name, &a, &mine).map(|a| (Some(a), format!("Signed up. On another device, log in as {name}."))),
                (Doing::LogIn, _) => match Account::log_in(&name, &a) {
                    Ok((_, there)) if there.key != mine.key => return post.send(Msg::Account(Err("This account opens another shelf. Sign up with another username for this one.".into()))),
                    // This computer's are known to work.
                    Ok((a, there)) => {
                        // But how things look may be newer there.
                        if there.set.as_ref().map(|s| s.changed) > mine.set.as_ref().map(|s| s.changed) {
                            mine.set = there.set;
                            post.send(Msg::Shared(mine.set.clone()));
                        }
                        a.save(&mine).map(|_| (Some(a), format!("Logged in as {name}.")))
                    }
                    Err(e) => Err(e),
                },
                (Doing::Password, Some(now)) => now.change_password(&a, &b, &mine).map(|a| (Some(a), "The password is changed. Your other devices stay open.".into())),
                (Doing::Delete, Some(now)) if Account::new(&now.name, &a) != now => Err(Oops::Wrong),
                (Doing::Delete, Some(now)) => now.delete().map(|_| (None, "The account is deleted. The shelf stays as it is.".into())),
                _ => return,
            };
            post.send(Msg::Account(r.map_err(|e| match (e, doing) {
                (Oops::Wrong, Doing::Password | Doing::Delete) => "That's not the password. If you changed it on another device, it's the new one that counts.".into(),
                (e, _) => e.to_string(),
            })));
        });
    }
}

impl Dialog {
    pub fn account(name: Option<String>) -> Dialog {
        let doing = if name.is_some() { Doing::Password } else { Doing::SignUp };
        Dialog::Account(AccountForm { doing, name: name.unwrap_or_default(), a: String::new(), b: String::new(), fresh: true, busy: false, problem: None })
    }
    pub fn new_folder(parent: Id) -> Dialog {
        Dialog::NewFolder { parent, name: String::new(), fresh: true, with: vec![] }
    }
    pub fn new_album(with: Vec<Id>) -> Dialog {
        Dialog::NewFolder { parent: Id::ALBUMS, name: String::new(), fresh: true, with }
    }
    pub fn rename(id: Id, name: String) -> Dialog {
        Dialog::Rename { id, name, fresh: true }
    }
    pub fn look(i: &Item) -> Dialog {
        let (c, p) = show::folder(i);
        let find = (COLOURS.iter().position(|x| *x == c).unwrap_or(0) as u8, FOLDER_ICONS.iter().position(|x| *x == p).unwrap_or(0) as u8);
        Dialog::Look { id: i.id, name: i.name.clone(), look: find }
    }
    pub fn purge(ids: Vec<Id>) -> Dialog {
        Dialog::Purge { ids }
    }
    pub fn from_telegram(to: Id) -> Dialog {
        Dialog::FromTelegram(FromTelegram { to: Some(to), search: String::new(), at: 0, not: HashSet::new() })
    }
    pub fn move_to(ids: Vec<Id>) -> Dialog {
        Dialog::MoveTo { ids, search: String::new(), at: 0 }
    }

    /// Whether it stays open.
    pub fn draw(&mut self, app: &mut App, e: &Arc<Engine>, ui: &mut Ui, full: Rect, f: &mut Files) -> bool {
        let t = app.t;
        let size = match self {
            Dialog::NewFolder { .. } | Dialog::Rename { .. } => vec2(380.0, 158.0),
            Dialog::Look { .. } => vec2(388.0, 284.0),
            Dialog::Purge { .. } => vec2(400.0, 160.0),
            Dialog::ToAlbum { .. } => vec2(360.0, (134.0 + 36.0 * e.albums().len() as f32).min(full.height() - 80.0).min(430.0)),
            Dialog::MoveTo { .. } => vec2(420.0, (full.height() - 80.0).min(460.0)),
            Dialog::FromTelegram(x) => x.size(e, full),
            Dialog::Key { .. } => vec2(480.0, 214.0),
            Dialog::Sync { .. } => vec2(450.0, 286.0),
            Dialog::Leave => vec2(430.0, 196.0),
            Dialog::Account(a) => vec2(430.0, match a.doing { Doing::SignUp => 392.0, Doing::LogIn | Doing::Password => 326.0, Doing::Delete => 270.0 }),
            Dialog::Passcode(p) => vec2(480.0, p.tall),
            Dialog::Sure(s) => vec2(430.0, if let Sure::ToSpare(..) = s { 214.0 } else { 178.0 }),
            Dialog::Face(_) => vec2(340.0, 400.0),
            Dialog::Guide { .. } => vec2((full.width() - 60.0).min(680.0), (full.height() - 48.0).min(780.0)),
            Dialog::News => vec2(430.0, app.new_version().map_or(150.0, |n| 112.0 + super::renew::notes(ui, &t, full.min, n, 390.0, false)).min(full.height() - 60.0)),
        };
        let mut stay = true;
        egui::Area::new(EId::unique("dialog")).order(egui::Order::Foreground).fixed_pos(full.min).show(ui.ctx(), |ui| {
            // It's as large as the window, or the wheel goes to what's behind.
            ui.expand_to_include_rect(full);
            let behind = ui.interact(full, EId::unique("dialog behind"), Sense::click());
            ui.painter().rect_filled(full, 0.0, Color32::from_black_alpha(if t.dark { 70 } else { 60 }));
            let r = Rect::from_center_size(full.center(), size);
            ui.interact(r, EId::unique("dialog itself"), Sense::click());
            ui.painter().rect(r, 10.0, if t.dark { t.side } else { t.bg }, Stroke::new(1.0, t.line), StrokeKind::Inside);
            let esc = ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape));
            let enter = ui.input(|i| i.key_pressed(Key::Enter));
            if behind.clicked() || esc {
                stay = false;
                return;
            }
            stay = self.inside(app, e, ui, r, f, enter);
        });
        stay
    }

    fn inside(&mut self, app: &mut App, e: &Arc<Engine>, ui: &mut Ui, r: Rect, f: &mut Files, enter: bool) -> bool {
        let t = app.t;
        let c = r.shrink(20.0);
        let title = |ui: &Ui, s: &str| text(ui.painter(), c.min + vec2(0.0, 9.0), Align2::LEFT_CENTER, s, 16.0, W::B, t.ink, c.width());
        // The buttons, from the right.
        let buttons = |ui: &mut Ui, go: &str, kind: Kind, on: bool| -> (bool, bool) {
            let w = wide(ui, go).max(90.0);
            let a = Rect::from_min_size(pos2(c.right() - w, c.bottom() - 34.0), vec2(w, 34.0));
            let x = wide(ui, "Cancel");
            let b = Rect::from_min_size(pos2(a.left() - 8.0 - x, a.top()), vec2(x, 34.0));
            let stop = button_at(ui, &t, b, "Cancel", Kind::Link, true).clicked();
            (button_at(ui, &t, a, go, kind, on).clicked(), stop)
        };
        let making = matches!(self, Dialog::NewFolder { .. });
        let album = matches!(self, Dialog::NewFolder { parent: Id::ALBUMS, .. });
        match self {
            Dialog::NewFolder { name, fresh, .. } | Dialog::Rename { name, fresh, .. } => {
                let new = *fresh;
                let id = EId::unique("dialog name");
                title(ui, if album { "New album" } else if making { "New folder" } else { "Rename" });
                let b = Rect::from_min_size(c.min + vec2(0.0, 30.0), vec2(c.width(), 36.0));
                field(ui, &t, b, id, name, Field { hint: "Name", ..Default::default() });
                if new {
                    *fresh = false;
                    ui.ctx().memory_mut(|m| m.request_focus(id));
                    // All but the ending, which mostly stays.
                    let stem = if making { 0 } else { name.rfind('.').filter(|n| *n > 0).map_or(name.chars().count(), |n| name[..n].chars().count()) };
                    let mut s = egui::text_edit::TextEditState::default();
                    s.cursor.set_char_range(Some(egui::text::CCursorRange::two(egui::text::CCursor::new(0), egui::text::CCursor::new(stem))));
                    s.store(ui.ctx(), id);
                }
                let good = !name.trim().is_empty();
                let (go, stop) = buttons(ui, if making { "Make" } else { "Rename" }, Kind::Main, good);
                if (go || enter) && good {
                    match self {
                        Dialog::NewFolder { parent: Id::ALBUMS, name, with, .. } => {
                            let Some(id) = e.new_album(name) else {
                                app.say("There's an album with that name, or it can't be used.");
                                return true;
                            };
                            if with.is_empty() {
                                app.say(format!("Made the album {}", name.trim()));
                            } else {
                                e.add_to_album(id, with);
                                app.say(format!("Added to {}", name.trim()));
                                f.let_go();
                            }
                        }
                        Dialog::NewFolder { parent, name, .. } => {
                            if e.new_folder(*parent, name).is_none() {
                                app.say("That name can't be used.");
                                return true;
                            }
                        }
                        Dialog::Rename { id, name, .. } => {
                            if !e.rename(*id, name) {
                                app.say("That name can't be used.");
                                return true;
                            }
                        }
                        _ => {}
                    }
                    return false;
                }
                !stop
            }
            Dialog::Look { id, name, look } => {
                title(ui, name);
                badge(ui.painter(), pos2(c.right() - 22.0, c.top() + 14.0), 44.0, COLOURS[look.0 as usize], FOLDER_ICONS[look.1 as usize]);
                for (n, col) in COLOURS.iter().enumerate() {
                    let b = Rect::from_center_size(pos2(c.left() + 14.0 + n as f32 * 38.0, c.top() + 66.0), vec2(30.0, 30.0));
                    let q = ui.interact(b, EId::unique(("colour", n)), Sense::click());
                    ui.painter().circle_filled(b.center(), 12.0, *col);
                    if look.0 as usize == n {
                        ui.painter().circle_stroke(b.center(), 15.5, Stroke::new(2.0, t.accent));
                    }
                    if q.clicked() {
                        look.0 = n as u8;
                    }
                }
                for (n, i) in FOLDER_ICONS.iter().enumerate() {
                    let b = Rect::from_min_size(pos2(c.left() + (n % 8) as f32 * 43.5, c.top() + 100.0 + (n / 8) as f32 * 46.0), vec2(40.0, 40.0));
                    let q = ui.interact(b, EId::unique(("picture", n)), Sense::click());
                    let on = look.1 as usize == n;
                    ui.painter().rect_filled(b, 9.0, if on { t.pick() } else if q.hovered() { t.soft } else { t.soft.gamma_multiply(0.55) });
                    icon(ui.painter(), *i, b.center(), 20.0, if on { t.link } else { t.ink });
                    if q.clicked() {
                        look.1 = n as u8;
                    }
                }
                let (go, stop) = buttons(ui, "Done", Kind::Main, true);
                if go || enter {
                    e.set_look(*id, Some(*look));
                    return false;
                }
                !stop
            }
            Dialog::Sync { id, name, path } => {
                title(ui, &format!("Keep “{name}” synced?"));
                let b = Rect::from_min_size(c.min + vec2(0.0, 32.0), vec2(c.width(), 42.0));
                ui.painter().rect_filled(b, 9.0, t.soft.gamma_multiply(0.7));
                icon(ui.painter(), Ic::Folder, pos2(b.left() + 20.0, b.center().y), 17.0, t.sub);
                let label = if path.is_some() { "Change…" } else { "Choose…" };
                let w = wide(ui, label);
                let k = Rect::from_min_size(pos2(b.right() - w - 5.0, b.center().y - 15.0), vec2(w, 30.0));
                if button_at(ui, &t, k, label, Kind::Link, true).clicked() {
                    let (post, id) = (app.post.clone(), *id);
                    let mut d = rfd::AsyncFileDialog::new().set_title("Which folder on this PC?");
                    if let Some(p) = path {
                        d = d.set_directory(p);
                    }
                    app.rt.spawn(async move {
                        if let Some(f) = d.pick_folder().await {
                            post.send(Msg::SyncFrom(id, Some(f.path().into())));
                        }
                    });
                }
                let (words, ink) = path.as_ref().map_or(("Which folder on this PC?".to_string(), t.sub), |p| (super::nice(p), t.ink));
                // The end of a long path says the most.
                let room = k.left() - b.left() - 48.0;
                let mut short = words.clone();
                while line(ui.painter(), &short, 13.0, W::M, ink, 9999.0).size().x > room && short.chars().count() > 4 {
                    short = format!("…{}", short.chars().skip(if short.starts_with('…') { 2 } else { 1 }).collect::<String>());
                }
                text(ui.painter(), pos2(b.left() + 38.0, b.center().y), Align2::LEFT_CENTER, &short, 13.0, W::M, ink, room + 4.0);
                let mut y = b.bottom() + 14.0;
                for (i, s) in [(Ic::Up, "What's new or changed in it goes up by itself, while Teleshelf runs."), (Ic::Trash, "Deleting a file on one side doesn't delete it on the other."), (Ic::Cloud, "Changes on the shelf don't come back to this folder.")] {
                    icon(ui.painter(), i, pos2(c.left() + 20.0, y + 10.0), 16.0, t.link);
                    y += para(ui.painter(), pos2(c.left() + 38.0, y + 1.0), s, 13.0, W::N, t.sub, c.width() - 40.0).height().max(18.0) + 9.0;
                }
                let (go, stop) = buttons(ui, "Keep synced", Kind::Main, path.is_some());
                if (go || enter) && let Some(p) = path.take() {
                    let (e, post, id) = (e.clone(), app.post.clone(), *id);
                    app.rt.spawn_blocking(move || {
                        if let Err(why) = e.add_backup(&p, Some(id)) {
                            post.send(Msg::Say(why));
                        }
                    });
                    return false;
                }
                !stop
            }
            Dialog::Purge { ids } => {
                let n = ids.len();
                title(ui, &if n == 1 { "Delete this for good?".to_string() } else { format!("Delete {n} for good?") });
                para(ui.painter(), c.min + vec2(0.0, 30.0), "It's deleted from the channel too and can't be brought back.", 13.5, W::N, t.sub, c.width());
                let (go, stop) = buttons(ui, "Delete for good", Kind::Danger, true);
                if go {
                    let (e2, ids) = (e.clone(), std::mem::take(ids));
                    app.rt.spawn_blocking(move || e2.purge(&ids));
                    return false;
                }
                !stop
            }
            Dialog::ToAlbum { ids } => {
                title(ui, "Add to album");
                let area = Rect::from_min_max(pos2(r.left() + 10.0, c.top() + 26.0), pos2(r.right() - 10.0, c.bottom() - 40.0));
                let mut u = ui.new_child(egui::UiBuilder::new().max_rect(area));
                u.set_clip_rect(area);
                let mut to = None;
                egui::ScrollArea::vertical().id_salt("to album").auto_shrink(false).show(&mut u, |ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    for a in e.albums() {
                        let (b, q) = ui.allocate_exact_size(vec2(area.width(), 36.0), Sense::click());
                        named(&q, &a.name);
                        if q.hovered() || q.has_focus() {
                            ui.painter().rect_filled(b, 8.0, t.ink.gamma_multiply(0.06));
                            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                        }
                        icon(ui.painter(), Ic::Photo, pos2(b.left() + 21.0, b.center().y), 19.0, t.sub);
                        let n = text(ui.painter(), pos2(b.right() - 12.0, b.center().y), Align2::RIGHT_CENTER, &show::number(a.files.len()), 12.5, W::N, t.sub, 60.0);
                        text(ui.painter(), pos2(b.left() + 42.0, b.center().y), Align2::LEFT_CENTER, &a.name, 13.5, W::M, t.ink, n.left() - b.left() - 52.0);
                        if q.clicked() {
                            to = Some(a.id);
                        }
                    }
                });
                if let Some(to) = to {
                    f.push(Act::AddTo(std::mem::take(ids), to));
                    return false;
                }
                let (go, stop) = buttons(ui, "New album…", Kind::Soft, true);
                if go {
                    f.push(Act::NewAlbum(std::mem::take(ids)));
                    return false;
                }
                !stop
            }
            Dialog::MoveTo { ids, search, at } => {
                title(ui, &if ids.len() == 1 { "Move to".to_string() } else { format!("Move {} files to", ids.len()) });
                let area = Rect::from_min_max(c.min + vec2(0.0, 28.0), pos2(c.right(), c.bottom() - 44.0));
                let (at, sure) = folder_list(ui, &t, e, f.top(), area, search, at, &mut None, ids, false);
                let mut to = at.clone().filter(|_| sure);
                let (go, stop) = buttons(ui, "Move here", Kind::Main, at.is_some());
                if go || enter {
                    to = at;
                }
                if let Some(To::Is(to)) = to {
                    f.push(Act::MoveTo(std::mem::take(ids), to));
                    return false;
                }
                !stop
            }
            Dialog::FromTelegram(x) => x.draw(app, e, ui, c, f, enter),
            Dialog::Key { text: key } => {
                title(ui, "Recovery key");
                para(ui.painter(), c.min + vec2(0.0, 26.0), "Whoever has this key and a bot in the channel can open all your files. Without it, nobody can, not even you.", 13.0, W::N, t.sub, c.width());
                let b = Rect::from_min_size(c.min + vec2(0.0, 74.0), vec2(c.width(), 48.0));
                ui.painter().rect_filled(b, 10.0, t.field);
                text(ui.painter(), b.center(), Align2::CENTER_CENTER, key, 15.5, W::M, t.ink, b.width() - 16.0);
                let k = Rect::from_min_size(pos2(c.right() - 90.0, c.bottom() - 34.0), vec2(90.0, 34.0));
                let done = button_at(ui, &t, k, "Done", Kind::Main, true).clicked();
                let w = wide(ui, "Copy");
                if button_at(ui, &t, Rect::from_min_size(pos2(k.left() - 8.0 - w, k.top()), vec2(w, 34.0)), "Copy", Kind::Link, true).clicked() {
                    ui.ctx().copy_text(key.clone());
                    app.say("Copied. Keep it somewhere safe.");
                }
                !(done || enter)
            }
            Dialog::News => {
                let Some(n) = app.new_version().cloned() else { return false };
                title(ui, &format!("What's new in {}", n.version));
                super::renew::notes(ui, &t, c.min + vec2(0.0, 32.0), &n, c.width(), true);
                let (go, stop) = buttons(ui, "Update", Kind::Main, true);
                if go || enter {
                    app.get_update();
                    return false;
                }
                !stop
            }
            Dialog::Guide { page } => {
                let mut x = c.left() - 6.0;
                for (n, (name, _)) in super::guide::PAGES.iter().enumerate() {
                    let b = Rect::from_min_size(pos2(x, r.top() + 12.0), vec2(wide(ui, name) - 4.0, 32.0));
                    let q = ui.interact(b, EId::unique(("guide", n)), Sense::click());
                    named(&q, name);
                    let on = *page == n;
                    if on || q.hovered() {
                        ui.painter().rect_filled(b, 9.0, if on { mix(t.side, t.accent, 0.16) } else { t.soft });
                    }
                    text(ui.painter(), b.center(), Align2::CENTER_CENTER, name, 13.0, W::M, if on { t.link } else { t.sub }, b.width());
                    if q.clicked() {
                        *page = n;
                    }
                    x = b.right() + 2.0;
                }
                let shut = icon_button(ui, &t, Rect::from_min_size(pos2(r.right() - 46.0, r.top() + 11.0), vec2(34.0, 34.0)), Ic::Close, "Close", t.sub).clicked();
                ui.painter().hline(r.x_range().shrink(1.0), r.top() + 54.0, Stroke::new(1.0, t.line));
                let area = Rect::from_min_max(pos2(r.left() + 1.0, r.top() + 55.0), r.max - vec2(1.0, 8.0));
                let mut u = ui.new_child(egui::UiBuilder::new().max_rect(area));
                u.set_clip_rect(area);
                let o = egui::ScrollArea::vertical().id_salt(("guide", *page)).auto_shrink(false).show(&mut u, |ui| {
                    let top = ui.min_rect().min;
                    let mut f = super::guide::Flow { cloud: app.set.look == crate::home::Look::Cloud, folder: app.set.folder_on, tray: app.set.tray, x: c.left(), w: c.width() - 6.0, y: top.y + 18.0, t: Th { side: t.page(), line: t.page(), ..t }, ui };
                    super::guide::PAGES[*page].1(&mut f);
                    let end = f.y + 8.0;
                    ui.allocate_rect(Rect::from_min_max(top, pos2(top.x + 10.0, end)), Sense::hover());
                });
                // It goes on below: the last lines fade, instead of being cut.
                let rest = o.content_size.y - area.height() - o.state.clamped_offset().y;
                if rest > 1.0 {
                    let back = if t.dark { t.side } else { t.bg };
                    let k = (rest / 40.0).min(1.0);
                    fade(ui.painter(), Rect::from_min_max(pos2(area.left(), area.bottom() - 56.0), area.max - vec2(12.0, 0.0)), back.gamma_multiply(0.0), back.gamma_multiply(k));
                    let b = Rect::from_center_size(pos2(area.center().x, area.bottom() - 16.0), vec2(30.0, 30.0));
                    icon(ui.painter(), Ic::Chevron, b.center(), 15.0, t.link.gamma_multiply(k));
                }
                !shut
            }
            Dialog::Account(a) => {
                let had = app.shelf.as_ref().is_some_and(|s| s.secrets.account.is_some());
                let tabs: &[(Doing, &str)] = if had { &[(Doing::Password, "Change password"), (Doing::Delete, "Delete account")] } else { &[(Doing::SignUp, "Sign up"), (Doing::LogIn, "Log in")] };
                let mut x = c.left() - 6.0;
                for (d, name) in tabs {
                    let b = Rect::from_min_size(pos2(x, r.top() + 14.0), vec2(wide(ui, name) - 2.0, 32.0));
                    let q = ui.interact(b, EId::unique(("account tab", *name)), Sense::click());
                    named(&q, name);
                    let on = a.doing == *d;
                    if on || q.hovered() {
                        ui.painter().rect_filled(b, 9.0, if on { mix(t.side, t.accent, 0.16) } else { t.soft });
                    }
                    text(ui.painter(), b.center(), Align2::CENTER_CENTER, name, 13.5, W::M, if on { t.link } else { t.sub }, b.width());
                    if q.clicked() && !on && !a.busy {
                        (a.doing, a.problem, a.fresh) = (*d, None, true);
                        a.a.zeroize();
                        a.b.zeroize();
                    }
                    x = b.right() + 2.0;
                }
                let mut y = r.top() + 58.0;
                let about = match a.doing {
                    Doing::SignUp => "Saves what opens this shelf, locked with your password. Nobody else can read it, not even the server.",
                    Doing::LogIn => "For an account that opens this shelf already.",
                    Doing::Password => "Other devices that are logged in stay open. They ask again when something is to be saved.",
                    Doing::Delete => "Only the account goes. The shelf and its files stay as they are, and other devices stay open.",
                };
                y += para(ui.painter(), pos2(c.left(), y), about, 12.5, W::N, t.sub, c.width()).height() + 12.0;
                let (mut first, mut last) = (None, None);
                let mut put = |ui: &mut Ui, label: &str, s: &mut String, secret: bool| {
                    text(ui.painter(), pos2(c.left() + 2.0, y + 8.0), Align2::LEFT_CENTER, label, 12.5, W::M, t.sub, c.width());
                    let q = field(ui, &t, Rect::from_min_size(pos2(c.left(), y + 18.0), vec2(c.width(), 34.0)), EId::unique(("account", label)), s, Field { secret, ..Default::default() });
                    named(&q, label);
                    first.get_or_insert(q.id);
                    last = Some(q.id);
                    y += 62.0;
                };
                if !had {
                    put(ui, "Username", &mut a.name, false);
                }
                put(ui, match a.doing { Doing::SignUp => "Password, 10 letters or more", Doing::Password => "Password now", _ => "Password" }, &mut a.a, true);
                match a.doing {
                    Doing::SignUp => put(ui, "The same password again", &mut a.b, true),
                    Doing::Password => put(ui, "New password, 10 letters or more", &mut a.b, true),
                    _ => {}
                }
                if a.fresh && let Some(id) = first {
                    a.fresh = false;
                    ui.ctx().memory_mut(|m| m.request_focus(id));
                }
                // Something was wrong: right back into the field.
                if a.problem.is_some() && !a.busy && ui.ctx().memory(|m| m.focused().is_none()) && let Some(id) = last {
                    ui.ctx().memory_mut(|m| m.request_focus(id));
                }
                if let Some(p) = &a.problem {
                    para(ui.painter(), pos2(c.left(), y - 4.0), p, 12.5, W::N, t.danger, c.width());
                }
                let (label, kind) = match a.doing {
                    Doing::SignUp => ("Sign up", Kind::Main),
                    Doing::LogIn => ("Log in", Kind::Main),
                    Doing::Password => ("Change it", Kind::Main),
                    Doing::Delete => ("Delete the account", Kind::Danger),
                };
                let good = !a.busy && !a.name.trim().is_empty() && !a.a.is_empty() && (matches!(a.doing, Doing::LogIn | Doing::Delete) || !a.b.is_empty());
                let (go, stop) = buttons(ui, if a.busy { "One moment…" } else { label }, kind, good);
                if (go || enter && a.doing != Doing::Delete) && good {
                    a.go(app);
                }
                !stop
            }
            Dialog::Passcode(p) => match p.draw(app, ui, r, enter) {
                super::lock::After::Stay => true,
                super::lock::After::Close => false,
                super::lock::After::SignUp => {
                    *self = Dialog::account(None);
                    true
                }
            },
            Dialog::Face(x) => {
                title(ui, "Your picture");
                x.draw(ui, &t, pos2(c.center().x, c.top() + 28.0));
                let (go, stop) = buttons(ui, "Use it", Kind::Main, true);
                if go || enter {
                    x.keep(app, e);
                    return false;
                }
                !stop
            }
            Dialog::Sure(s) => {
                let (head, words, label) = match s {
                    Sure::TrashHere(n, size) => (format!("Move {} to this PC's trash?", show::count(*n, "file", "files")), format!("{} were found on the shelf, byte for byte. They're looked at once more before they go, and any that changed stay. Until you empty the trash, you can put them back.", show::size(*size)), "Move to the trash"),
                    Sure::ToSpare(name, left) => (
                        format!("Make {name} your shelf?"),
                        if *left > 0 { format!("{} still missing there, and the files they belong to would be lost to this shelf. Only do this if your main channel is gone.", show::count(*left, "part is", "parts are")) } else { "Everything has been copied there. Teleshelf uses only that channel from then on, and leaves the main one as it is. You then need a new spare one.".into() },
                        "Go on with it",
                    ),
                    Sure::NoSpare(name) => (format!("Stop copying to {name}?"), "What's there stays, but nothing new follows. You can delete the channel in Telegram.".into(), "Stop copying"),
                    Sure::NoAlbum(_, name) => (format!("Delete the album {name}?"), "Only the album goes. The photos and videos in it stay on the shelf.".into(), "Delete the album"),
                };
                title(ui, &head);
                para(ui.painter(), c.min + vec2(0.0, 28.0), &words, 13.5, W::N, t.sub, c.width());
                let (go, stop) = buttons(ui, label, Kind::Danger, true);
                if go {
                    match s {
                        Sure::TrashHere(..) => f.prefs.trash_here(app, e),
                        Sure::ToSpare(..) => app.move_to_spare(),
                        Sure::NoSpare(_) => {
                            e.set_spare(None);
                            f.prefs.spare_changed();
                            app.save();
                        }
                        Sure::NoAlbum(id, _) => f.drop_album(e, *id),
                    }
                    return false;
                }
                !stop
            }
            Dialog::Leave => {
                let user = app.shelf.as_ref().and_then(|s| s.secrets.account.as_ref()).map(|a| a.name.clone());
                title(ui, if user.is_some() { "Log out on this PC?" } else { "Remove the shelf from this PC?" });
                let left = e.transfers().iter().filter(|x| x.kind == crate::engine::Way::Up).count();
                let s = if left > 0 {
                    format!("{} aren't in the channel yet. What's only in Teleshelf's own folder would be lost. Everything in the channel stays, and you can restore it with your recovery key.", show::count(left, "file", "files"))
                } else if let Some(n) = &user {
                    format!("The shelf is taken off this PC, and your files stay in the channel. To open them again, here or anywhere, log in as {n}. Make sure you know your password.")
                } else {
                    "Your files stay in the channel. To open them again, here or anywhere, you need your recovery key. Make sure you have it.".into()
                };
                para(ui.painter(), c.min + vec2(0.0, 28.0), &s, 13.5, W::N, if left > 0 { t.warn } else { t.sub }, c.width());
                let (go, stop) = buttons(ui, if user.is_some() { "Log out" } else { "Remove from this PC" }, Kind::Danger, true);
                if go {
                    app.leave();
                    return false;
                }
                !stop
            }
        }
    }
}

/// Where something is to go.
#[derive(Clone)]
enum To {
    Is(Id),
    /// A folder that has to be made first.
    New(String),
}

/// A field to look for a folder, and all of them below it. Returns the one
/// that's chosen, and whether that's to be it. `first` is what's chosen at the
/// beginning, `but` can't be, and with `make` there may be a new one.
#[allow(clippy::too_many_arguments)]
fn folder_list(ui: &mut Ui, t: &Th, e: &Engine, top: (&str, Ic), r: Rect, search: &mut String, at: &mut usize, first: &mut Option<Id>, but: &[Id], make: bool) -> (Option<To>, bool) {
    let id = EId::unique("move search");
    let b = Rect::from_min_size(r.min, vec2(r.width(), 34.0));
    field(ui, t, b, id, search, Field { hint: if make { "Find a folder, or name a new one" } else { "Find a folder" }, ..Default::default() });
    if ui.ctx().memory(|m| m.focused().is_none()) {
        ui.ctx().memory_mut(|m| m.request_focus(id));
    }
    let w = search.trim().to_lowercase();
    let mut folders: Vec<(To, String, usize, (Color32, Ic))> = e.look(|ix| {
        let mut out = vec![];
        if top.0.to_lowercase().contains(&w) {
            out.push((To::Is(Id::ROOT), top.0.to_string(), 0, (COLOURS[0], top.1)));
        }
        let mut stack: Vec<(Id, usize)> = vec![(Id::ROOT, 0)];
        while let Some((at, deep)) = stack.pop() {
            if at != Id::ROOT
                && let Some(i) = ix.get(at)
            {
                // Not into itself, nor below.
                if but.contains(&at) || i.name.starts_with(".Trash-") {
                    continue;
                }
                if i.name.to_lowercase().contains(&w) {
                    out.push((To::Is(at), i.name.clone(), if w.is_empty() { deep - 1 } else { 0 }, show::folder(i)));
                }
            }
            let kids: Vec<Id> = ix.children(at).filter(|i| i.is_dir()).map(|i| i.id).collect();
            stack.extend(kids.into_iter().rev().map(|k| (k, deep + 1)));
        }
        out
    });
    if make
        && !folders.iter().any(|f| f.1.to_lowercase() == w)
        && let Some(n) = crate::model::clean_name(search.trim())
    {
        folders.push((To::New(n.clone()), format!("New folder “{n}”"), 0, (t.button, Ic::Plus)));
    }
    let area = Rect::from_min_max(pos2(r.left() - 10.0, b.bottom() + 8.0), pos2(r.right() + 10.0, r.bottom()));
    let mut scroll = egui::ScrollArea::vertical().id_salt("move").auto_shrink(false);
    if let Some(n) = first.take().and_then(|x| folders.iter().position(|f| matches!(f.0, To::Is(i) if i == x))) {
        *at = n;
        scroll = scroll.vertical_scroll_offset((n as f32 * 32.0 - area.height() / 2.0 + 16.0).max(0.0));
    }
    let last = folders.len().saturating_sub(1);
    let step = ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::ArrowDown) as i32 - i.consume_key(Modifiers::NONE, Key::ArrowUp) as i32);
    *at = (*at as i32 + step).clamp(0, last as i32) as usize;
    let mut sure = false;
    let mut u = ui.new_child(egui::UiBuilder::new().max_rect(area));
    u.set_clip_rect(area);
    scroll.show_rows(&mut u, 32.0, folders.len(), |ui, range| {
        for n in range {
            let (_, name, deep, look) = &folders[n];
            let (b, q) = ui.allocate_exact_size(vec2(area.width(), 32.0), Sense::click());
            if n == *at || q.hovered() {
                ui.painter().rect_filled(b, 8.0, if n == *at { t.pick() } else { t.soft.gamma_multiply(0.5) });
            }
            let x = b.left() + 20.0 + *deep as f32 * 18.0;
            badge(ui.painter(), pos2(x, b.center().y), 21.0, look.0, look.1);
            text(ui.painter(), pos2(x + 18.0, b.center().y), Align2::LEFT_CENTER, name, 13.0, W::M, t.ink, b.right() - x - 26.0);
            if q.clicked() {
                *at = n;
            }
            sure |= q.double_clicked();
        }
    });
    if folders.is_empty() {
        text(ui.painter(), area.center(), Align2::CENTER_CENTER, "No folder like that", 13.0, W::N, t.sub, 300.0);
    }
    (folders.get(*at).map(|f| f.0.clone()), sure)
}

/// Waits for files that are passed on to the channel, and puts them in a
/// folder.
pub struct FromTelegram {
    /// The folder to begin with.
    to: Option<Id>,
    search: String,
    at: usize,
    /// Those that aren't to be added now.
    not: HashSet<i32>,
}

impl FromTelegram {
    const LINE: f32 = 27.0;

    fn size(&self, e: &Engine, full: Rect) -> egui::Vec2 {
        match e.stray_count() {
            0 => vec2(450.0, 318.0),
            n => vec2(460.0, (330.0 + Self::LINE * n.min(7) as f32).min(full.height() - 50.0)),
        }
    }

    fn draw(&mut self, app: &mut App, e: &Arc<Engine>, ui: &mut Ui, c: Rect, f: &mut Files, enter: bool) -> bool {
        let t = app.t;
        e.expect_strays();
        ui.ctx().request_repaint_after(std::time::Duration::from_secs(2));
        let l = e.strays();
        text(ui.painter(), c.min + vec2(0.0, 9.0), Align2::LEFT_CENTER, "Add files from Telegram", 16.0, W::B, t.ink, c.width());
        let foot = c.bottom() - 34.0;
        if l.is_empty() {
            let name = if app.set.channel_title.is_empty() { "your channel".into() } else { format!("“{}”", app.set.channel_title) };
            let mut y = c.top() + 36.0;
            for (n, s) in ["In any chat in Telegram, select the files and press Forward.".to_string(), format!("Send them to {name}, the channel of your shelf."), "They show up here. Nothing is uploaded again.".into()].iter().enumerate() {
                ui.painter().circle_filled(pos2(c.left() + 11.0, y + 9.0), 11.0, mix(t.side, t.accent, 0.22));
                text(ui.painter(), pos2(c.left() + 11.0, y + 9.0), Align2::CENTER_CENTER, &(n + 1).to_string(), 12.0, W::B, t.link, 20.0);
                y += para(ui.painter(), pos2(c.left() + 34.0, y), s, 13.5, W::N, t.ink, c.width() - 34.0).height().max(19.0) + 11.0;
            }
            y += 2.0;
            y += para(ui.painter(), pos2(c.left(), y), "They stay as they were sent, so they aren't encrypted. You can encrypt them later. Pictures sent as photos are the smaller versions Telegram keeps.", 12.5, W::N, t.sub, c.width()).height();
            let all = e.looks_for_all();
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(60));
            let turn = ui.input(|i| i.time) as f32 * 4.0;
            let dots: Vec<_> = (0..=16).map(|n| pos2(c.left() + 8.0, foot + 17.0) + egui::Vec2::angled(turn + n as f32 * 0.25) * 6.5).collect();
            ui.painter().add(egui::Shape::line(dots, Stroke::new(2.0, t.accent)));
            text(ui.painter(), pos2(c.left() + 24.0, foot + 17.0), Align2::LEFT_CENTER, if all { "Looking through the channel…" } else { "Waiting for files…" }, 13.0, W::M, t.sub, 220.0);
            let label = "Look for files that are there already";
            if !all && button_at(ui, &t, Rect::from_min_size(pos2(c.left() - 14.0, y + 4.0), vec2(wide(ui, label), 30.0)), label, Kind::Link, true).clicked() {
                e.look_for_all_strays();
            }
            return !button_at(ui, &t, Rect::from_min_size(pos2(c.right() - 78.0, foot), vec2(78.0, 34.0)), "Close", Kind::Soft, true).clicked();
        }

        self.not.retain(|m| l.iter().any(|s| s.msg == *m));
        let some: Vec<i32> = l.iter().filter(|s| !self.not.contains(&s.msg)).map(|s| s.msg).collect();
        let bytes: u64 = l.iter().filter(|s| !self.not.contains(&s.msg)).map(|s| s.size).sum();
        // All or none of them.
        let label = if self.not.is_empty() { "Choose none" } else { "Choose all" };
        let w = wide(ui, label);
        if button_at(ui, &t, Rect::from_min_size(pos2(c.right() - w + 14.0, c.top() - 5.0), vec2(w, 28.0)), label, Kind::Link, true).clicked() {
            self.not = if self.not.is_empty() { l.iter().map(|s| s.msg).collect() } else { HashSet::new() };
        }
        let h = Self::LINE * l.len().min(7) as f32;
        let least = c.bottom() - 34.0 - 14.0 - 170.0;
        let area = Rect::from_min_max(pos2(c.left() - 8.0, c.top() + 30.0), pos2(c.right() + 8.0, (c.top() + 30.0 + h).min(least)));
        let mut u = ui.new_child(egui::UiBuilder::new().max_rect(area));
        u.set_clip_rect(area);
        egui::ScrollArea::vertical().id_salt("strays").auto_shrink(false).show_rows(&mut u, Self::LINE, l.len(), |ui, range| {
            for s in &l[range] {
                let (b, q) = ui.allocate_exact_size(vec2(area.width(), Self::LINE), Sense::click());
                named(&q, &s.name);
                if q.hovered() || q.has_focus() {
                    ui.painter().rect_filled(b, 6.0, t.ink.gamma_multiply(0.06));
                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                }
                let (on, p) = (!self.not.contains(&s.msg), ui.painter());
                let k = Rect::from_center_size(pos2(b.left() + 17.0, b.center().y), vec2(17.0, 17.0));
                if on {
                    p.rect_filled(k, 5.0, t.button);
                    super::files::check(p, k.center(), 7.5, Th::ON);
                } else {
                    p.rect(k, 5.0, t.field, Stroke::new(1.5, t.sub), StrokeKind::Inside);
                }
                let kind = crate::media::kind(&s.name);
                icon(p, show::kind_icon(kind), pos2(b.left() + 41.0, b.center().y), 15.0, show::kind_colour(kind));
                let g = text(p, pos2(b.right() - 12.0, b.center().y), Align2::RIGHT_CENTER, &show::size(s.size), 12.0, W::N, t.sub, 90.0);
                text(p, pos2(b.left() + 55.0, b.center().y), Align2::LEFT_CENTER, &s.name, 13.0, W::N, if on { t.ink } else { t.sub }, g.left() - b.left() - 65.0);
                if q.clicked() && !self.not.remove(&s.msg) {
                    self.not.insert(s.msg);
                }
            }
        });
        let y = area.bottom() + 10.0;
        text(ui.painter(), pos2(c.left(), y + 8.0), Align2::LEFT_CENTER, "Put them in", 12.0, W::M, t.sub, 200.0);
        let (to, sure) = folder_list(ui, &t, e, f.top(), Rect::from_min_max(pos2(c.left(), y + 22.0), pos2(c.right(), foot - 12.0)), &mut self.search, &mut self.at, &mut self.to, &[], true);

        let label = if some.is_empty() { "Add".into() } else { format!("Add {}", show::count(some.len(), "file", "files")) };
        let w = wide(ui, &label).max(90.0);
        let go = Rect::from_min_size(pos2(c.right() - w, foot), vec2(w, 34.0));
        let x = wide(ui, "Later");
        let stop = button_at(ui, &t, Rect::from_min_size(pos2(go.left() - 8.0 - x, foot), vec2(x, 34.0)), "Later", Kind::Link, true).clicked();
        text(ui.painter(), pos2(c.left(), foot + 17.0), Align2::LEFT_CENTER, &if some.is_empty() { String::new() } else { show::size(bytes) }, 12.5, W::N, t.sub, 120.0);
        if (button_at(ui, &t, go, &label, Kind::Main, !some.is_empty()).clicked() || sure || enter)
            && !some.is_empty()
            && let Some(to) = to
        {
            let to = match to {
                To::Is(id) => id,
                To::New(name) => e.new_folder(Id::ROOT, &name).unwrap_or(Id::ROOT),
            };
            self.search.clear();
            self.to = Some(to);
            let place = if to == Id::ROOT { f.top().0.into() } else { e.look(|ix| ix.get(to).map(|i| i.name.clone())).unwrap_or_default() };
            let rest = some.len() < l.len();
            let (e, post) = (e.clone(), app.post.clone());
            app.rt.spawn(async move {
                post.send(Msg::Say(match e.take_strays(&some, to).await {
                    Ok(0) => "Those are no longer in the channel.".into(),
                    Ok(n) => format!("Added {} to {place}", show::count(n, "file", "files")),
                    Err(e) => e.to_string(),
                }));
            });
            // The others may go somewhere else.
            if !rest {
                f.push(Act::Go(to));
            }
            return rest;
        }
        !stop
    }
}
