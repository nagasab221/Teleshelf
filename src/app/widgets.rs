//! Buttons, fields and the like.

use super::theme::*;
use eframe::egui::{self, Align2, Color32, CursorIcon, Id, Rect, Response, Role, Sense, Stroke, StrokeKind, Ui, WidgetInfo, pos2, vec2};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// The one thing to do here.
    Main,
    Soft,
    /// Words only.
    Link,
    Danger,
}

pub fn named(r: &Response, what: &str) {
    let what = what.to_string();
    r.widget_info(|| WidgetInfo::labeled(Role::Button, true, &what));
}

fn glow(ui: &Ui, r: &Response) -> f32 {
    if r.hovered() && r.enabled() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    ui.ctx().animate_bool_with_time(r.id.with("h"), r.hovered() || r.has_focus(), 0.1)
}

fn focus_line(ui: &Ui, t: &Th, r: &Response, round: f32) {
    if r.has_focus() {
        ui.painter().rect_stroke(r.rect.expand(1.0), round + 1.0, Stroke::new(1.5, t.accent), StrokeKind::Outside);
    }
}

/// A button in a given place.
pub fn button_at(ui: &mut Ui, t: &Th, rect: Rect, label: &str, kind: Kind, on: bool) -> Response {
    let r = ui.interact(rect, Id::unique(("button", label, rect.min.x as i32, rect.min.y as i32)), if on { Sense::click() } else { Sense::hover() });
    let h = if on { glow(ui, &r) } else { 0.0 };
    let round = (rect.height() / 2.0).min(7.0);
    let (fill, ink) = match kind {
        Kind::Main => (mix(t.button, Color32::WHITE, h * 0.10), Th::ON),
        Kind::Soft if t.dark => (mix(t.soft, t.accent, h * 0.12), t.ink),
        // Seen on white as well as on the blue behind chats.
        Kind::Soft => (t.button.gamma_multiply(0.13 + h * 0.08), t.ink),
        Kind::Link => (t.accent.gamma_multiply(h * 0.12), t.link),
        Kind::Danger => (t.danger.gamma_multiply(0.14 + h * 0.10), t.danger),
    };
    let (fill, ink) = if on { (fill, ink) } else { (fill.gamma_multiply(0.45), ink.gamma_multiply(0.5)) };
    ui.painter().rect_filled(rect, round, fill);
    text(ui.painter(), rect.center(), Align2::CENTER_CENTER, label, 13.0, W::M, ink, rect.width() - 12.0);
    focus_line(ui, t, &r, round);
    named(&r, label);
    r
}

/// How wide a button for these words is.
pub fn wide(ui: &Ui, label: &str) -> f32 {
    line(ui.painter(), label, 13.0, W::M, Color32::WHITE, 999.0).size().x + 28.0
}

pub fn icon_button(ui: &mut Ui, t: &Th, rect: Rect, i: Ic, tip: &str, color: Color32) -> Response {
    let r = ui.interact(rect, Id::unique(("icon", tip, rect.min.x as i32, rect.min.y as i32)), Sense::click());
    let h = glow(ui, &r);
    ui.painter().rect_filled(rect.shrink(2.0), 8.0, t.ink.gamma_multiply(h * 0.08));
    icon(ui.painter(), i, rect.center(), (rect.height() * 0.58).min(20.0), mix(color, t.ink, h * 0.5));
    focus_line(ui, t, &r, 8.0);
    named(&r, tip);
    r.on_hover_text(tip)
}

pub struct Field<'a> {
    pub hint: &'a str,
    pub secret: bool,
    pub bad: bool,
    pub round: f32,
    pub size: f32,
    /// Room for other things in it.
    pub left: f32,
    pub right: f32,
    /// No edge until it's used.
    pub quiet: bool,
}

impl Default for Field<'_> {
    fn default() -> Self {
        Field { hint: "", secret: false, bad: false, round: 9.0, size: 13.5, left: 11.0, right: 11.0, quiet: false }
    }
}

pub fn field(ui: &mut Ui, t: &Th, rect: Rect, id: Id, s: &mut String, f: Field) -> Response {
    let focus = ui.ctx().memory(|m| m.has_focus(id));
    let edge = if f.bad { t.danger } else if focus { t.accent } else if f.quiet { if t.dark { t.field } else { t.line } } else { mix(t.line, t.sub, 0.35) };
    ui.painter().rect(rect, f.round, t.field, Stroke::new(if focus { 1.5 } else { 1.0 }, edge), StrokeKind::Inside);
    let inner = Rect::from_min_max(rect.min + vec2(f.left, 0.0), rect.max - vec2(f.right, 0.0));
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(inner).layout(egui::Layout::left_to_right(egui::Align::Center)));
    // The editor puts Arabic words in the wrong order. So it's drawn here
    // instead, and the cursor too as long as it's at the end.
    let rtl = !f.secret && right_to_left(s);
    let at_end = egui::text_edit::TextEditState::load(ui.ctx(), id).and_then(|s| s.cursor.char_range()).is_some_and(|c| c.is_empty() && c.primary.index.0 == s.chars().count());
    if rtl {
        child.visuals_mut().selection.stroke.color = Color32::TRANSPARENT;
        child.visuals_mut().selection.bg_fill = Color32::TRANSPARENT;
    }
    if rtl && at_end {
        child.visuals_mut().text_cursor.stroke.color = Color32::TRANSPARENT;
    }
    let r = child.add(
        egui::TextEdit::singleline(s)
            .id(id)
            .password(f.secret)
            .frame(egui::Frame::NONE)
            .margin(egui::Margin::ZERO)
            .font(font(f.size, W::N))
            .text_color(if rtl { Color32::TRANSPARENT } else { t.ink })
            .hint_text(egui::RichText::new(f.hint).color(t.sub.gamma_multiply(0.8)))
            .desired_width(inner.width()),
    );
    if rtl {
        let p = ui.painter().with_clip_rect(inner);
        let left = pos2(inner.left(), inner.center().y);
        if focus && let Some(c) = egui::text_edit::TextEditState::load(ui.ctx(), id).and_then(|s| s.cursor.char_range()).filter(|c| !c.is_empty()) {
            let (a, b) = (c.primary.index.0.min(c.secondary.index.0), c.primary.index.0.max(c.secondary.index.0));
            let x = |n: usize| {
                let upto = s.char_indices().nth(n).map_or(s.len(), |c| c.0);
                left.x + line(&p, &s[..upto], f.size, W::N, t.ink, inner.width()).size().x
            };
            p.rect_filled(Rect::from_x_y_ranges(x(a)..=x(b), (left.y - 9.0)..=(left.y + 9.0)), 2.0, ui.visuals().selection.bg_fill);
        }
        text(&p, left, Align2::LEFT_CENTER, s, f.size, W::N, t.ink, inner.width());
        if focus && at_end {
            // New letters go on at the left of the last words.
            let from = s.char_indices().rev().find(|c| c.1.is_ascii_alphanumeric()).map_or(0, |c| c.0 + 1);
            let x = left.x + line(&p, &s[..from], f.size, W::N, t.ink, inner.width()).size().x;
            p.vline(x, (left.y - 8.0)..=(left.y + 8.0), Stroke::new(1.6, t.accent));
        }
    }
    // Beside the words is in the field, too.
    // Not a stop of its own for the Tab key.
    let all = ui.interact(rect, id.with("all"), Sense::CLICK);
    if all.clicked() {
        r.request_focus();
    }
    if all.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::Text);
    }
    r
}

pub fn switch_at(ui: &mut Ui, t: &Th, right_center: egui::Pos2, name: &str, on: &mut bool) -> Response {
    let rect = Rect::from_min_size(right_center - vec2(36.0, 10.0), vec2(36.0, 20.0));
    let mut r = ui.interact(rect.expand(6.0), Id::unique(("switch", name)), Sense::click());
    if r.clicked() {
        *on = !*on;
        r.mark_changed();
    }
    glow(ui, &r);
    let k = ui.ctx().animate_bool_with_time(r.id, *on, 0.12);
    ui.painter().rect_filled(rect, 10.0, mix(mix(t.sub, t.side, 0.5), t.button, k));
    ui.painter().circle_filled(pos2(rect.left() + 10.0 + 16.0 * k, rect.center().y), 7.0, Color32::WHITE);
    let (state, what) = (*on, name.to_string());
    r.widget_info(|| WidgetInfo::selected(Role::Switch, true, state, &what));
    r
}

pub const MENU: f32 = 214.0;

/// A line in a menu.
pub fn item(ui: &mut Ui, t: &Th, i: Ic, label: &str) -> bool {
    item_c(ui, t, i, label, t.ink)
}

pub fn item_c(ui: &mut Ui, t: &Th, i: Ic, label: &str, color: Color32) -> bool {
    let (rect, r) = ui.allocate_exact_size(vec2(MENU, 29.0), Sense::click());
    let h = glow(ui, &r);
    ui.painter().rect_filled(rect, 6.0, t.ink.gamma_multiply(h * 0.08));
    let quiet = if color == t.ink { t.sub } else { color };
    icon(ui.painter(), i, pos2(rect.left() + 17.0, rect.center().y), 17.0, quiet);
    text(ui.painter(), pos2(rect.left() + 34.0, rect.center().y), Align2::LEFT_CENTER, label, 13.0, W::N, color, rect.width() - 42.0);
    named(&r, label);
    let hit = r.clicked();
    if hit {
        ui.close();
    }
    hit
}

pub fn gap(ui: &mut Ui, t: &Th) {
    let (r, _) = ui.allocate_exact_size(vec2(MENU, 9.0), Sense::hover());
    ui.painter().hline(r.x_range().shrink(6.0), r.center().y, Stroke::new(1.0, t.line));
}

/// The circle of one of several things to choose from.
pub fn ring_button(p: &egui::Painter, t: &Th, at: egui::Pos2, on: bool) {
    let (w, c) = if on { (5.5, t.accent) } else { (1.8, t.sub) };
    p.circle_stroke(at, 9.5 - w / 2.0, Stroke::new(w, c));
}

/// Folder picture: a coloured ball.
pub fn badge(p: &egui::Painter, center: egui::Pos2, size: f32, color: Color32, i: Ic) {
    ball(p, center, size / 2.0, color);
    icon(p, i, center, size * 0.52, Th::ON);
}

/// File picture: a coloured disc.
pub fn disc(p: &egui::Painter, center: egui::Pos2, size: f32, color: Color32, i: Ic) {
    p.circle_filled(center, size / 2.0, color);
    icon(p, i, center, size * 0.46, Th::ON);
}

/// A slider from 0 to 1. Returns whether it moved, and whether it was let go.
pub fn slide(ui: &Ui, t: &Th, b: Rect, name: &str, now: &mut f32) -> (bool, bool) {
    let q = ui.interact(b.expand2(vec2(8.0, -6.0)), Id::unique(("slider", name)), Sense::click_and_drag());
    let mut moved = false;
    if let Some(p) = q.interact_pointer_pos() {
        let new = ((p.x - b.left()) / b.width()).clamp(0.0, 1.0);
        moved = new != *now;
        *now = new;
    }
    let (p, y) = (ui.painter(), b.center().y);
    let x = b.left() + b.width() * *now;
    p.rect_filled(Rect::from_x_y_ranges(b.x_range(), y - 1.5..=y + 1.5), 1.5, mix(t.soft, t.sub, 0.35));
    p.rect_filled(Rect::from_x_y_ranges(b.left()..=x, y - 1.5..=y + 1.5), 1.5, t.accent);
    p.circle_filled(pos2(x, y), if q.hovered() || q.dragged() { 7.5 } else { 6.5 }, t.accent);
    if q.hovered() || q.dragged() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    named(&q, name);
    (moved, q.drag_stopped() || q.clicked())
}

/// A line in a menu of choices: ticked, or with an arrow that says which way.
pub fn choice(ui: &mut Ui, t: &Th, label: &str, on: bool, way: Option<Ic>, w: f32) -> bool {
    let (r, q) = ui.allocate_exact_size(vec2(w, 28.0), Sense::click());
    named(&q, label);
    if q.hovered() || q.has_focus() {
        ui.painter().rect_filled(r, 6.0, t.ink.gamma_multiply(0.08));
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    let c = if on { t.link } else { t.ink };
    text(ui.painter(), pos2(r.left() + 12.0, r.center().y), Align2::LEFT_CENTER, label, 13.0, if on { W::M } else { W::N }, c, w - 40.0);
    if on {
        let at = pos2(r.right() - 16.0, r.center().y);
        match way {
            Some(i) => icon(ui.painter(), i, at, 14.0, c),
            None => super::files::check(ui.painter(), at, 6.0, c),
        }
    }
    q.clicked()
}

/// On a folder's badge: what changes in it on this computer goes up.
pub fn sync_mark(p: &egui::Painter, center: egui::Pos2, size: f32, under: Color32) {
    let r = (size * 0.22).max(5.5);
    let c = center + vec2(size * 0.37, size * 0.34);
    p.circle_filled(c, r + 1.5, under);
    p.circle_filled(c, r, COLOURS[2]);
    icon_w(p, Ic::Sync, c, r * 1.6, 2.6, Th::ON);
}
