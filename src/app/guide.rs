//! The pages that explain things: shown on the first launch, and again from
//! the settings.

use super::theme::*;
use super::widgets::*;
use eframe::egui::{self, Align2, Color32, Id as EId, Rect, Sense, Stroke, StrokeKind, Ui, pos2, vec2};

/// Draws one thing under the other.
pub struct Flow<'a> {
    pub ui: &'a mut Ui,
    pub t: Th,
    /// Which look is on, and whether there's a folder: it's explained as it is.
    pub cloud: bool,
    pub folder: bool,
    /// Whether it stays in the panel when the window is closed.
    pub tray: bool,
    pub x: f32,
    pub w: f32,
    pub y: f32,
}

/// Words in ** are stronger.
fn rich(ui: &Ui, s: &str, size: f32, c: Color32, strong: Color32, width: f32) -> std::sync::Arc<egui::Galley> {
    let mut job = egui::text::LayoutJob::default();
    job.wrap.max_width = width;
    for (n, part) in s.split("**").enumerate() {
        let bold = n % 2 == 1;
        let mut f = egui::TextFormat::simple(font(size, if bold { W::M } else { W::N }), if bold { strong } else { c });
        f.line_height = Some((size * 1.42).round());
        job.append(part, 0.0, f);
    }
    ui.painter().layout_job(job)
}

impl Flow<'_> {
    pub fn title(&mut self, s: &str) {
        text(self.ui.painter(), pos2(self.x, self.y + 13.0), Align2::LEFT_CENTER, s, 21.0, W::B, self.t.ink, self.w);
        self.y += 34.0;
    }
    pub fn small_title(&mut self, s: &str) {
        text(self.ui.painter(), pos2(self.x, self.y + 9.0), Align2::LEFT_CENTER, s, 13.5, W::M, self.t.ink, self.w);
        self.y += 24.0;
    }
    pub fn para(&mut self, s: &str) {
        self.words(s, self.t.sub);
    }
    pub fn words(&mut self, s: &str, c: Color32) {
        let g = rich(self.ui, s, 13.5, c, self.t.ink, self.w);
        let h = g.size().y;
        self.ui.painter().galley(pos2(self.x, self.y), g, c);
        self.y += h + 12.0;
    }
    pub fn gap(&mut self, h: f32) {
        self.y += h;
    }

    /// A card around whatever `f` draws.
    pub fn card(&mut self, fill: Color32, edge: Color32, f: impl FnOnce(&mut Flow)) {
        let under = self.ui.painter().add(egui::Shape::Noop);
        let (x, w, top) = (self.x, self.w, self.y);
        self.x += 14.0;
        self.w -= 28.0;
        self.y += 12.0;
        f(self);
        (self.x, self.w) = (x, w);
        let r = Rect::from_min_max(pos2(x, top), pos2(x + w, self.y));
        self.ui.painter().set(under, egui::epaint::RectShape::new(r, 12.0, fill, Stroke::new(1.0, edge), StrokeKind::Inside));
        self.y += 12.0;
    }
    pub fn plain(&self) -> (Color32, Color32) {
        if self.t.dark { (self.t.side, self.t.side) } else { (self.t.bg, self.t.line) }
    }

    /// An icon with a heading and what there is to say about it.
    pub fn point(&mut self, i: Ic, c: Color32, head: &str, s: &str) {
        badge(self.ui.painter(), pos2(self.x + 15.0, self.y + 15.0), 30.0, c, i);
        let x = self.x + 42.0;
        text(self.ui.painter(), pos2(x, self.y + 7.0), Align2::LEFT_CENTER, head, 13.5, W::M, self.t.ink, self.w - 42.0);
        let g = rich(self.ui, s, 13.0, self.t.sub, self.t.ink, self.w - 42.0);
        let h = g.size().y;
        self.ui.painter().galley(pos2(x, self.y + 18.0), g, self.t.sub);
        self.y += (18.0 + h).max(30.0) + 14.0;
    }

    /// A numbered step, with a button if there's somewhere to go. Says
    /// whether it was pressed.
    pub fn step(&mut self, n: usize, s: &str, go: Option<&str>) -> bool {
        let c = pos2(self.x + 11.0, self.y + 10.0);
        self.ui.painter().circle_filled(c, 11.0, mix(self.t.side, self.t.accent, 0.22));
        text(self.ui.painter(), c, Align2::CENTER_CENTER, &n.to_string(), 12.0, W::M, self.t.link, 20.0);
        let x = self.x + 32.0;
        let bw = go.map_or(0.0, |g| wide(self.ui, g) + 12.0);
        let g = rich(self.ui, s, 13.5, mix(self.t.sub, self.t.ink, 0.45), self.t.ink, self.w - 32.0 - bw);
        let h = g.size().y;
        self.ui.painter().galley(pos2(x, self.y + 0.5), g, self.t.ink);
        let mut hit = false;
        if let Some(l) = go {
            let b = Rect::from_min_size(pos2(self.x + self.w - bw + 12.0, self.y - 5.0), vec2(bw - 12.0, 30.0));
            hit = button_at(self.ui, &self.t, b, l, Kind::Soft, true).clicked();
        }
        self.y += h.max(if go.is_some() { 25.0 } else { 20.0 }) + 11.0;
        hit
    }

    /// Something to unfold.
    pub fn fold(&mut self, head: &str, open_first: bool, f: impl FnOnce(&mut Flow)) {
        let id = EId::unique(("fold", head));
        let mut open = self.ui.data(|d| d.get_temp::<bool>(id)).unwrap_or(open_first);
        let r = Rect::from_min_size(pos2(self.x - 6.0, self.y), vec2(line(self.ui.painter(), head, 13.0, W::M, self.t.link, self.w).size().x + 32.0, 26.0));
        let q = self.ui.interact(r, id, Sense::click());
        named(&q, head);
        if q.hovered() || q.has_focus() {
            self.ui.painter().rect_filled(r, 8.0, self.t.accent.gamma_multiply(0.10));
            self.ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        if q.clicked() {
            open = !open;
            self.ui.data_mut(|d| d.insert_temp(id, open));
        }
        // An arrow that points down when it's open.
        let c = pos2(r.left() + 13.0, r.center().y);
        let k = if open { [vec2(-4.0, -2.0), vec2(0.0, 2.5), vec2(4.0, -2.0)] } else { [vec2(-2.0, -4.0), vec2(2.5, 0.0), vec2(-2.0, 4.0)] };
        self.ui.painter().add(egui::Shape::line(k.iter().map(|v| c + *v).collect(), Stroke::new(1.7, self.t.link)));
        text(self.ui.painter(), pos2(r.left() + 25.0, r.center().y), Align2::LEFT_CENTER, head, 13.0, W::M, self.t.link, self.w);
        self.y += 34.0;
        if open {
            f(self);
        }
    }

    pub fn ask(&mut self, q: &str, a: &str) {
        text(self.ui.painter(), pos2(self.x, self.y + 8.0), Align2::LEFT_CENTER, q, 13.0, W::M, self.t.ink, self.w);
        let g = rich(self.ui, a, 13.0, self.t.sub, self.t.ink, self.w);
        let h = g.size().y;
        self.ui.painter().galley(pos2(self.x, self.y + 18.0), g, self.t.sub);
        self.y += 18.0 + h + 11.0;
    }

    pub fn tick_box(&mut self, s: &str, on: &mut bool) {
        let g = rich(self.ui, s, 13.5, self.t.ink, self.t.ink, self.w - 34.0);
        let r = Rect::from_min_size(pos2(self.x, self.y), vec2(self.w, g.size().y + 12.0));
        let q = self.ui.interact(r, EId::unique(("tick", s)), Sense::click());
        let b = Rect::from_center_size(pos2(self.x + 11.0, r.center().y), vec2(20.0, 20.0));
        if q.clicked() {
            *on = !*on;
        }
        if q.hovered() {
            self.ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        let edge = if q.hovered() || q.has_focus() || *on { self.t.accent } else { self.t.sub };
        self.ui.painter().rect(b, 6.0, if *on { self.t.button } else { self.t.field }, Stroke::new(1.5, edge), StrokeKind::Inside);
        if *on {
            super::files::check(self.ui.painter(), b.center(), 6.0, Th::ON);
        }
        self.ui.painter().galley(pos2(self.x + 32.0, self.y + 6.0), g, self.t.ink);
        let state = *on;
        q.widget_info(|| egui::WidgetInfo::selected(egui::Role::CheckBox, true, state, s));
        self.y += r.height() + 6.0;
    }
}

/// PC, lock, channel: the whole idea in one picture.
fn drawing(f: &mut Flow) {
    let r = Rect::from_min_size(pos2(f.x, f.y), vec2(f.w, 116.0));
    let (fill, edge) = f.plain();
    let p = f.ui.painter().clone();
    p.rect(r, 14.0, fill, Stroke::new(1.0, edge), StrokeKind::Inside);
    let t = f.t;
    let y = r.top() + 46.0;
    let xs = [r.left() + r.width() * 0.16, r.center().x, r.right() - r.width() * 0.16];
    for (n, (i, c, s)) in [(Ic::Screen, COLOURS[2], "Your computer"), (Ic::Key, COLOURS[4], "Locked with your key"), (Ic::Cloud, COLOURS[0], "Your private channel")].into_iter().enumerate() {
        badge(&p, pos2(xs[n], y), 48.0, c, i);
        text(&p, pos2(xs[n], y + 42.0), Align2::CENTER_CENTER, s, 12.5, W::M, t.ink, r.width() / 3.0);
        if n < 2 {
            let (a, b) = (xs[n] + 36.0, xs[n + 1] - 36.0);
            // Files on their way.
            let time = f.ui.input(|i| i.time) as f32;
            p.extend(egui::Shape::dashed_line(&[pos2(a, y), pos2(b, y)], Stroke::new(1.5, t.line.lerp_to_gamma(t.sub, 0.4)), 4.0, 5.0));
            let k = (time * 0.35 + n as f32 * 0.5).fract();
            let x = a + (b - a) * k;
            let near = (k.min(1.0 - k) * 6.0).min(1.0);
            let q = Rect::from_center_size(pos2(x, y), vec2(13.0, 16.0));
            p.rect_filled(q, 3.0, (if n == 0 { t.link } else { COLOURS[4].lerp_to_gamma(Color32::WHITE, 0.25) }).gamma_multiply(near));
        }
    }
    f.ui.ctx().request_repaint_after(std::time::Duration::from_millis(33));
    f.y = r.bottom() + 16.0;
}

/// Asked for the first page: how it works.
pub fn how(f: &mut Flow) {
    drawing(f);
    f.point(Ic::Drop, COLOURS[2], "You add files", "Drop them on this window, or copy them into the Teleshelf folder on your computer. Any kind, any size.");
    f.point(Ic::Key, COLOURS[4], "They're locked before they leave", "Every file is encrypted on your computer. Telegram, or anyone who gets into the channel, only sees scrambled files with meaningless names.");
    f.point(Ic::Cloud, COLOURS[0], "A bot puts them in your private channel", "The bot and the channel are yours, and your files go nowhere else. An account is optional: it only saves your codes, locked with your password, for your next device.");
    f.point(Ic::Eye, COLOURS[3], "You use them as if they were here", "Everything is listed all the time. A file is fetched from the channel when you open it, and what you use stays on the computer until space is needed.");
    ticks_told(f);
}

fn ticks_told(f: &mut Flow) {
    let (fill, edge) = f.plain();
    f.card(fill, edge, |f| {
        for (two, a) in [(false, "**One tick:** the file is only on this computer so far. Don't delete the original yet."), (true, "**Two ticks:** it's in the channel.")] {
            ticks(f.ui.painter(), pos2(f.x + 19.0, f.y + 9.0), two, if two { f.t.link } else { f.t.sub });
            let g = rich(f.ui, a, 13.0, f.t.sub, f.t.ink, f.w - 34.0);
            let h = g.size().y;
            f.ui.painter().galley(pos2(f.x + 32.0, f.y), g, f.t.ink);
            f.y += h + 8.0;
        }
        f.y += 4.0;
    });
}

pub fn risks(f: &mut Flow) {
    let c = COLOURS[1];
    f.point(Ic::Warn, c, "Telegram may put an end to it", "Teleshelf isn't made or approved by Telegram, and Telegram's rules for bots don't allow using them as cloud storage. It could remove the bot or the channel, or limit your account, without a warning. If only the bot goes, you make a new one and carry on. **If the channel goes, the files in it are gone.**");
    f.point(Ic::Copy, c, "Keep another copy of what you can't lose", "Think of the shelf as extra room. It shouldn't be the only place for your photos or your work. A **spare channel** (in the settings) keeps a second copy at Telegram, for when only the channel is lost. It doesn't help if Telegram closes your account.");
    f.point(Ic::Key, c, "The recovery key is the only way in", "The setup makes it and shows it to you. Without it nobody can open the files on another computer, or after this one breaks. Not you, not us, not Telegram.");
    f.point(Ic::Chat, c, "Leave the channel's messages alone", "Each message Teleshelf posts is a piece of your files. If you delete one in Telegram, that file is broken. Your own messages in between do no harm.");
    f.point(Ic::Up, COLOURS[4], "Large collections take time", "Files go up as fast as your line and Telegram allow. On a line of 10 Mbit/s, 100 GB take about a day. It carries on by itself after a break, but the computer has to be on.");
}

pub fn needs(f: &mut Flow) {
    f.point(Ic::Chat, COLOURS[0], "A Telegram account, open on this computer or your phone", "The channel will belong to this account. If you lose the account, you may lose the channel, so turn on **two-step verification** in Telegram's settings.");
    f.point(Ic::Code, COLOURS[3], "An API ID and hash", "Two codes that Telegram hands out for free to anyone who wants to use it from another app. You get them on Telegram's website.");
    f.point(Ic::Star, COLOURS[4], "A bot", "A small helper account that moves the files, so that Teleshelf never signs in as you or sees your chats. You make it in a chat, in a minute.");
    f.point(Ic::Folder, COLOURS[2], "A private channel", "That's where the files go. Only you and the bot are in it.");
    f.point(Ic::Key, COLOURS[1], "A safe place for the recovery key", "A password manager is best. A sheet of paper works too.");
}

pub fn daily(f: &mut Flow) {
    if f.cloud {
        f.point(Ic::Drop, COLOURS[2], "Adding files", "Drop files or whole folders on the window, or press **+** beside the search. They go into the folder that's open.");
        f.point(Ic::Folder, COLOURS[0], "Finding your way", "The strip on the left has everything by kind, and next to it are your folders. Opening one closes the one beside it. Drag the edge of the folders to make room for long names.");
        f.point(Ic::Up, COLOURS[3], "While files go up", "A ring on the strip shows how far they are. Click it for the details, or to pause.");
    } else {
        f.point(Ic::Drop, COLOURS[2], "Adding files", "Drop files or whole folders on the window. Folders show up on the left like chats. Files dropped outside a folder land in **Quick drop**.");
    }
    if f.folder {
        f.point(Ic::Home, COLOURS[0], "The folder on your computer", &format!("**{}** is the same shelf. Open, save and edit files there with any program, and the changes go up by themselves. A file that's only in the cloud comes here first when a program opens it, and until then the program may stand still{}", if cfg!(windows) { "The folder Teleshelf" } else { "~/Teleshelf" }, if cfg!(windows) { ". A small window shows how far it is." } else { "." }));
    }
    f.point(Ic::Eye, COLOURS[4], "Opening and choosing", "A click opens. To choose something instead, point at it and click the small **box**. Then every click chooses, until you press **Esc**. Under Photos and Videos, the box beside a month takes all of it. **Ctrl** and **Shift** work too.");
    f.point(Ic::Plane, COLOURS[0], "Files that are in Telegram already", "Forward them from any chat to the channel of your shelf. They show up here, and you choose a folder for them; nothing is uploaded again. You can delete them in the old chat, but not in the channel. An open **lock** beside a file means that it isn't encrypted, as it was sent by Telegram itself. **Encrypt** in its menu fetches it and sends it again, encrypted.");
    f.point(Ic::Copy, COLOURS[7], "Copied once", &format!("Whatever you drop here, or send with **Copy to Teleshelf once** in {}, goes up as it is now. If you change it on your computer later, that stays there.", crate::os::FILE_MANAGER));
    f.point(Ic::Sync, COLOURS[2], "Kept synced", &format!("With **Keep synced with Teleshelf** in {}, or **Sync from this PC** in a folder's menu, what's new or changed in the folder goes up by itself: right away, or every hour or once a day, as you choose under **Synced folders** in the settings. It has a green sign. Deleting on one side doesn't delete on the other.", crate::os::FILE_MANAGER));
    f.point(Ic::Music, COLOURS[6], "Music", "A click plays a track, and those after it. The bar at the bottom has the speed, too, for lessons and recordings. **Space** pauses.");
    f.point(Ic::Sort, COLOURS[5], "Sorting", "The button at the top sorts by name, date or size. Each folder remembers it.");
    f.point(Ic::Get, COLOURS[0], "Opens right away, or not", "A small **screen** beside a file means that it's on this computer, as the original or a copy, and opens right away. A **cloud with an arrow** means that it's only in the channel and is downloaded first.");
    f.point(Ic::Copy, COLOURS[1], "Copy and paste", "Right-click a picture and choose **Copy picture** to paste it into a chat or document. **Ctrl+C** and **Ctrl+V** work with files too, from and to your file manager. A copied screenshot can be pasted here.");
    f.point(Ic::Screen, COLOURS[3], "Without a connection", "Right-click a file or folder and choose **Keep on this PC** to always have it here. **Free up space here** does the opposite: it stays in the channel only.");
    f.point(Ic::Trash, COLOURS[1], "Deleting", "Deleted files wait in the trash, where you can put them back. After 30 days they leave the channel too. You can change that in the settings.");
    f.point(Ic::Photo, COLOURS[2], "Photos and videos", "They're all together under **Photos** and **Videos**, with favourites and albums, and the calendar at the top goes to a month. Videos play right here. For large ones a small 720p version is made, which starts at once on any line; **Original** switches to the full one.");
    f.point(Ic::Pack, COLOURS[3], "Making room", "Under **Storage** in the settings, Teleshelf checks which files in a folder of this PC are safe on the shelf and could be deleted here, and finds files that are on the shelf more than once.");
    f.point(Ic::Lock, COLOURS[2], "A passcode", "Set one in the settings if others use this computer. Teleshelf asks for it when it starts and after a while without use, and **Ctrl+L** locks it at once. Forgot it? Your account or the recovery key gets you back in.");
    let shut = if f.tray {
        format!("Teleshelf keeps running, with an icon in the {}, so that uploads finish. Quit it from the icon's menu or with **Ctrl+Q**.", crate::os::PANEL)
    } else {
        "Teleshelf quits, and uploads go on when you open it again. **Keep running when the window is closed** in the settings lets them finish.".into()
    };
    f.point(Ic::Dots, COLOURS[5], "Closing the window", &shut);
    if crate::update::possible() {
        f.point(Ic::Down, COLOURS[2], "Updates", "When a new version is out, a card appears on the left. **Update** fetches it and starts Teleshelf again; uploads go on where they were.");
    }
    if !f.folder {
        f.point(Ic::Home, COLOURS[0], "A folder for other programs", "Teleshelf can also be a normal folder on this computer, to save and edit files with any program. Switch it on in the settings, under **Folder on this PC**.");
    }
    ticks_told(f);
}

pub fn elsewhere(f: &mut Flow) {
    f.words("Your shelf isn't tied to this computer. To open it on another one, after a new installation, or when this computer breaks:", f.t.sub);
    if crate::account::there() {
        f.step(1, "**With an account:** install Teleshelf there, press **Log in**, and enter your username and password. That's all.", None);
        f.words("Without one:", f.t.sub);
    }
    f.step(1, "Install Teleshelf there, press **Log in**, then **Use the recovery key instead**.", None);
    f.step(2, "Enter your API ID and hash and a bot token. They can be new ones: the files don't depend on them.", None);
    f.step(3, "Make the bot an admin of **the same channel**.", None);
    f.step(4, "Enter your **recovery key**. All folders and files come back within minutes, and each file is fetched when you open it.", None);
    f.gap(6.0);
    f.small_title("If something goes wrong");
    f.ask("The bot was banned or deleted", "Make a new one with BotFather, add it to the channel as an admin, then remove the shelf from this PC in the settings and bring it back with the new bot's token. Nothing in the channel is lost.");
    f.ask("The channel was deleted or banned", "If you have a **spare channel**, open it in the settings and choose **Go on with the spare channel**. Without one, the files are gone, except for what's still on this computer: save copies of it.");
    f.ask("I lost the recovery key", "As long as Teleshelf works on this computer, you can see it again under Settings, Account. If it doesn't, the files can't be opened any more.");
    f.ask("I forgot the passcode", "On the page that asks for it, log in again or enter the recovery key. That takes the passcode off, and you can set a new one.");
    f.ask("Somebody saw my bot token", "Send **/revoke** to BotFather to replace it. Your files stay locked either way, but with the token someone could delete them.");
}

pub const PAGES: [(&str, fn(&mut Flow)); 4] = [("How it works", how), ("Every day", daily), ("Risks", risks), ("Another computer", elsewhere)];
