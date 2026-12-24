//! The bar on top of the window, and its edges: drawn here, not by the desktop.

use super::theme::*;
use eframe::egui::{self, Align2, Color32, Id, Rect, Sense, Stroke, StrokeKind, Ui, ViewportCommand, pos2, vec2};

pub const BAR: f32 = 28.0;
const BUTTON: f32 = 36.0;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Do {
    Minimize,
    Maximize,
    Close,
}

fn maximized(ctx: &egui::Context) -> bool {
    ctx.input(|i| i.viewport().maximized.unwrap_or(false))
}

/// Whether the lock on it was clicked; it's there if there's a passcode.
pub fn bar(ui: &mut Ui, t: &Th, r: Rect, title: &str, lock: bool) -> bool {
    let max = maximized(ui.ctx());
    ui.painter().rect_filled(r, 0.0, t.bar);
    // First, so that the buttons on it get their clicks.
    let q = ui.interact(r, Id::unique("title bar"), Sense::click_and_drag());
    if q.double_clicked() {
        ui.ctx().send_viewport_cmd(ViewportCommand::Maximized(!max));
    } else if q.drag_started_by(egui::PointerButton::Primary) {
        hand_over(ui.ctx(), ViewportCommand::StartDrag);
    }
    text(ui.painter(), pos2(r.left() + 12.0, r.center().y), Align2::LEFT_CENTER, title, 12.0, W::M, t.bar_ink, r.width() - 5.0 * BUTTON);
    let mut x = r.right();
    for what in [Do::Close, Do::Maximize, Do::Minimize] {
        x -= BUTTON;
        let b = Rect::from_min_size(pos2(x, r.top()), vec2(BUTTON, r.height()));
        let name = match what {
            Do::Close => "Close",
            Do::Maximize if max => "Make smaller",
            Do::Maximize => "Fill the screen",
            Do::Minimize => "Minimize",
        };
        let q = ui.interact(b, Id::unique(("window", name)), Sense::click());
        super::widgets::named(&q, name);
        let h = ui.ctx().animate_bool_with_time(q.id, q.hovered(), 0.1);
        let (over, lit) = if what == Do::Close { (Color32::from_rgb(0xe0, 0x3b, 0x3b), Color32::WHITE) } else { (mix(t.bar, t.bar_ink, 0.18), mix(t.bar_ink, Color32::WHITE, if t.dark { 0.7 } else { 0.0 })) };
        let p = ui.painter();
        p.rect_filled(b, 0.0, mix(t.bar, over, h));
        let (c, s) = (b.center(), Stroke::new(1.2, mix(t.bar_ink, lit, h)));
        match what {
            Do::Minimize => {
                p.hline(c.x - 5.0..=c.x + 5.0, c.y, s);
            }
            Do::Maximize if max => {
                p.add(egui::Shape::line(vec![c + vec2(-2.0, -2.5), c + vec2(-2.0, -5.0), c + vec2(5.0, -5.0), c + vec2(5.0, 2.0), c + vec2(2.5, 2.0)], s));
                p.rect_stroke(Rect::from_min_max(c + vec2(-5.0, -2.0), c + vec2(2.0, 5.0)), 0.0, s, StrokeKind::Middle);
            }
            Do::Maximize => {
                p.rect_stroke(Rect::from_center_size(c, vec2(9.0, 9.0)), 0.0, s, StrokeKind::Middle);
            }
            Do::Close => {
                p.line_segment([c + vec2(-4.5, -4.5), c + vec2(4.5, 4.5)], s);
                p.line_segment([c + vec2(-4.5, 4.5), c + vec2(4.5, -4.5)], s);
            }
        }
        if q.clicked() {
            ui.ctx().send_viewport_cmd(match what {
                Do::Close => ViewportCommand::Close,
                Do::Maximize => ViewportCommand::Maximized(!max),
                Do::Minimize => ViewportCommand::Minimized(true),
            });
        }
    }
    if !lock {
        return false;
    }
    let b = Rect::from_min_size(pos2(x - BUTTON, r.top()), vec2(BUTTON, r.height()));
    let q = ui.interact(b, Id::unique("lock"), Sense::click()).on_hover_text("Lock (Ctrl+L)");
    super::widgets::named(&q, "Lock");
    let h = ui.ctx().animate_bool_with_time(q.id, q.hovered(), 0.1);
    ui.painter().rect_filled(b, 0.0, mix(t.bar, t.bar_ink, h * 0.18));
    icon(ui.painter(), Ic::Lock, b.center(), 15.0, mix(t.bar_ink, Color32::WHITE, if t.dark { h * 0.7 } else { 0.0 }));
    q.clicked()
}

fn handed() -> Id {
    Id::unique("mouse handed over")
}

/// Leaves the mouse to the desktop, which moves or resizes the window with it.
fn hand_over(ctx: &egui::Context, what: ViewportCommand) {
    ctx.send_viewport_cmd(what);
    ctx.data_mut(|d| d.insert_temp(handed(), true));
    ctx.request_repaint();
}

/// Lets go of the mouse after that. On Wayland nobody says when the button
/// comes up, so it would seem to be held for good.
pub fn let_go(ctx: &egui::Context, raw: &mut egui::RawInput) {
    if ctx.data_mut(|d| d.remove_temp::<bool>(handed())).is_none() {
        return;
    }
    // Far away, so that it's no click on anything.
    let pos = pos2(-1e4, -1e4);
    let up = egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed: false, modifiers: Default::default() };
    raw.events.splice(0..0, [egui::Event::PointerMoved(pos), up, egui::Event::PointerGone]);
}

/// The shape of the pointer, once everything is drawn: a hand over whatever
/// can be clicked. Those that need another shape have set it themselves.
pub fn pointer(ctx: &egui::Context, edge: Option<egui::CursorIcon>) {
    // The edge is on top of everything.
    if let Some(c) = edge {
        return ctx.set_cursor_icon(c);
    }
    if ctx.output(|o| o.cursor_icon) != egui::CursorIcon::Default {
        return;
    }
    // Areas that only take note of a click beside other things.
    let plain = ["title bar", "behind", "viewer bg", "drawer behind", "drawer itself", "dialog behind", "dialog itself"].map(Id::unique);
    let over: Vec<Id> = ctx.viewport(|v| v.interact_widgets.hovered.iter().copied().filter(|i| !plain.contains(i)).collect());
    // Clicked and dragged alike are the handles of scroll bars.
    if over.into_iter().filter_map(|i| ctx.read_response(i)).any(|r| r.enabled() && r.sense.senses_click() && r.sense != (Sense::CLICK | Sense::DRAG)) {
        ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
    }
}

/// A thin line around the window, and its edges to resize it with.
pub fn edges(ctx: &egui::Context, t: &Th) -> Option<egui::CursorIcon> {
    if maximized(ctx) || ctx.input(|i| i.viewport().fullscreen.unwrap_or(false)) {
        return None;
    }
    let r = ctx.content_rect();
    ctx.layer_painter(egui::LayerId::new(egui::Order::Foreground, Id::unique("window edge"))).rect_stroke(r, 0.0, Stroke::new(1.0, mix(t.bar, t.bar_ink, 0.22)), StrokeKind::Inside);
    let at = ctx.input(|i| i.pointer.hover_pos())?;
    // Someone is dragging something else.
    if ctx.input(|i| i.pointer.primary_down() && !i.pointer.primary_pressed()) {
        return None;
    }
    const GRIP: f32 = 5.0;
    const CORNER: f32 = 13.0;
    let sides = [at.x - r.left(), r.right() - at.x, at.y - r.top(), r.bottom() - at.y];
    let [l, rt, tp, b] = sides.map(|d| d < GRIP);
    let [cl, cr, ct, cb] = sides.map(|d| d < CORNER);
    use egui::CursorIcon as C;
    use egui::viewport::ResizeDirection as D;
    let (dir, cursor) = match () {
        _ if (tp && cl) || (l && ct) => (D::NorthWest, C::ResizeNwSe),
        _ if (tp && cr) || (rt && ct) => (D::NorthEast, C::ResizeNeSw),
        _ if (b && cl) || (l && cb) => (D::SouthWest, C::ResizeNeSw),
        _ if (b && cr) || (rt && cb) => (D::SouthEast, C::ResizeNwSe),
        _ if l => (D::West, C::ResizeHorizontal),
        _ if rt => (D::East, C::ResizeHorizontal),
        _ if tp => (D::North, C::ResizeVertical),
        _ if b => (D::South, C::ResizeVertical),
        _ => return None,
    };
    if ctx.input(|i| i.pointer.primary_pressed()) {
        hand_over(ctx, ViewportCommand::BeginResize(dir));
    }
    Some(cursor)
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Event, PointerButton};

    /// Dragging the bar moves the window, and the mouse isn't stuck after it.
    #[test]
    fn dragging_the_bar_hands_the_mouse_over_and_gets_it_back() {
        let ctx = egui::Context::default();
        super::super::theme::install(&ctx);
        let frame = |events: Vec<Event>| {
            let mut raw = egui::RawInput { screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(800.0, 500.0))), events, ..Default::default() };
            let_go(&ctx, &mut raw);
            let mut over = false;
            let mut out = ctx.run_ui(raw, |ui| {
                bar(ui, &DARK, Rect::from_min_size(pos2(0.0, 0.0), vec2(800.0, BAR)), "Test", false);
                over = ui.interact(Rect::from_min_size(pos2(50.0, 100.0), vec2(80.0, 30.0)), Id::unique("button"), Sense::click()).hovered();
            });
            out.textures_delta.clear();
            (out.viewport_output.values().any(|v| v.commands.contains(&ViewportCommand::StartDrag)), over)
        };
        let press = |pos| Event::PointerButton { pos, button: PointerButton::Primary, pressed: true, modifiers: Default::default() };
        frame(vec![]);
        for _ in 0..3 {
            frame(vec![Event::PointerMoved(pos2(200.0, 14.0))]);
            frame(vec![press(pos2(200.0, 14.0))]);
            assert!(frame(vec![Event::PointerMoved(pos2(230.0, 18.0))]).0, "it moves");
            frame(vec![Event::PointerGone]);
            frame(vec![Event::PointerMoved(pos2(80.0, 110.0))]);
            assert!(frame(vec![]).1, "the button sees the mouse");
        }
    }
}
