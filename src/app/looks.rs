//! Choosing between the two looks, each with a little picture of it.

use super::theme::*;
use super::widgets::{named, ring_button};
use crate::home::Look;
use eframe::egui::{self, Align2, Color32, CornerRadius, Id, Painter, Rect, Sense, Stroke, StrokeKind, Ui, pos2, vec2};

/// Draws both next to each other from `at`. Returns how high they are.
pub fn choose(ui: &mut Ui, t: &Th, at: egui::Pos2, width: f32, now: &mut Look) -> f32 {
    let w = (width - 16.0) / 2.0;
    let inner = w - 24.0;
    let pic = vec2(inner, (inner * 0.62).round());
    let all = [(Look::Chat, "Chat", "Folders are chats, and files stand in them as messages. Like Telegram."), (Look::Cloud, "Cloud", "A column of folders on the left, files as cards or a list. Like a cloud drive.")];
    let words = all.map(|a| para(ui.painter(), pos2(-9000.0, -9000.0), a.2, 12.5, W::N, t.sub, inner - 4.0).height());
    let h = 12.0 + pic.y + 38.0 + words[0].max(words[1]) + 14.0;
    for (n, (look, name, what)) in all.into_iter().enumerate() {
        let r = Rect::from_min_size(at + vec2(n as f32 * (w + 16.0), 0.0), vec2(w, h));
        let q = ui.interact(r, Id::unique(("look", name)), Sense::click());
        named(&q, name);
        let on = *now == look;
        let hover = ui.ctx().animate_bool_with_time(q.id, q.hovered() || q.has_focus(), 0.1);
        let p = ui.painter();
        let line = if on { Stroke::new(2.0, t.accent) } else { Stroke::new(1.0, mix(t.edge(), t.accent, hover * 0.6)) };
        p.rect(r, 12.0, t.card(), line, StrokeKind::Inside);
        let m = Rect::from_min_size(r.min + vec2(12.0, 12.0), pic);
        small(&p.with_clip_rect(m.intersect(ui.clip_rect())), t, m, look);
        p.rect_stroke(m, 6.0, Stroke::new(1.0, t.edge()), StrokeKind::Inside);
        let y = m.bottom() + 20.0;
        text(p, pos2(m.left() + 2.0, y), Align2::LEFT_CENTER, name, 15.0, W::M, t.ink, inner - 40.0);
        ring_button(p, t, pos2(m.right() - 11.0, y), on);
        para(p, pos2(m.left() + 2.0, m.bottom() + 34.0), what, 12.5, W::N, t.sub, inner - 4.0);
        if q.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        if q.clicked() || q.has_focus() && ui.input(|i| i.key_pressed(egui::Key::Space)) {
            *now = look;
        }
    }
    h
}

/// The window, very small. Measured on a picture that's 320 wide.
pub fn small(p: &Painter, t: &Th, m: Rect, look: Look) {
    let k = m.width() / 320.0;
    let at = |x: f32, y: f32, w: f32, h: f32| Rect::from_min_size(m.min + vec2(x, y) * k, vec2(w, h) * k);
    let fill = |r: Rect, round: f32, c: Color32| {
        p.rect_filled(r, round * k, c);
    };
    let ball = |x: f32, y: f32, d: f32, c: Color32| {
        p.circle_filled(m.min + vec2(x + d / 2.0, y + d / 2.0) * k, d / 2.0 * k, c);
    };
    // Sky, sun and hills.
    let photo = |r: Rect, n: usize| {
        const ALL: [(u32, u32, u32); 6] = [(0xf3b27a, 0xf7e3b0, 0xa8553a), (0x7fc1e8, 0xfdf6d8, 0x2f7f8f), (0x9fd3c4, 0xfffbe0, 0x3f7a4e), (0xf0a3a0, 0xfff0d0, 0x8a3f58), (0xa9d6f2, 0xfffdf0, 0xc9a577), (0x28405f, 0xf4ecd0, 0x1c5a78)];
        let c = |v: u32| Color32::from_rgb((v >> 16) as u8, (v >> 8) as u8, v as u8);
        let (sky, sun, hill) = ALL[n % ALL.len()];
        p.rect_filled(r, 3.0 * k, c(sky));
        let s = r.size();
        p.circle_filled(r.min + s * vec2([0.7, 0.3, 0.75, 0.6, 0.4, 0.25][n % 6], 0.3), s.y * 0.13, c(sun));
        let l: Vec<egui::Pos2> = [(0.0, 0.66), (0.3, 0.45), (0.55, 0.68), (0.78, 0.5), (1.0, 0.68)].iter().map(|q| r.min + s * vec2(q.0, q.1)).collect();
        for w in l.windows(2) {
            p.add(egui::Shape::convex_polygon(vec![w[0], w[1], pos2(w[1].x, r.bottom()), pos2(w[0].x, r.bottom())], c(hill), Stroke::NONE));
        }
    };
    let ink = mix(t.ink, t.side, 0.12);
    fill(m, 6.0, t.page());
    p.rect_filled(at(0.0, 0.0, 320.0, 12.0), CornerRadius { nw: 6, ne: 6, sw: 0, se: 0 }, t.bar);
    let below = 200.0;
    if look == Look::Chat {
        fade(p, at(114.0, 12.0, 206.0, below), t.chat, t.chat_end);
        fill(at(0.0, 12.0, 22.0, below), 0.0, t.rail);
        fill(at(22.0, 12.0, 92.0, below), 0.0, t.side);
        fill(at(22.0, 52.0, 92.0, 30.0), 0.0, t.sel);
        for n in 0..5 {
            let y = 27.0 + n as f32 * 30.0;
            fill(at(6.0, 28.0 + n as f32 * 20.0, 10.0, 8.0), 2.0, t.rail_ink);
            ball(28.0, y, 20.0, COLOURS[[0, 2, 4, 6, 3][n]]);
            fill(at(54.0, y + 4.0, 38.0, 4.0), 2.0, if n == 1 { Color32::WHITE } else { ink });
            fill(at(54.0, y + 13.0, 50.0, 3.0), 1.5, if n == 1 { t.sel_ink } else { t.sub });
        }
        photo(at(208.0, 44.0, 48.0, 40.0), 0);
        photo(at(259.0, 44.0, 48.0, 40.0), 1);
        photo(at(208.0, 87.0, 99.0, 46.0), 2);
        fill(at(196.0, 143.0, 111.0, 26.0), 7.0, t.bubble);
        ball(202.0, 147.0, 18.0, COLOURS[3]);
        fill(at(226.0, 151.0, 56.0, 4.0), 2.0, t.ink);
        fill(at(226.0, 160.0, 34.0, 3.0), 1.5, t.bubble_sub);
        return;
    }
    fill(at(0.0, 12.0, 20.0, below), 0.0, t.rail);
    fill(at(20.0, 12.0, 54.0, below), 0.0, if t.dark { mix(t.side, t.rail, 0.5) } else { t.side });
    fill(at(2.0, 25.0, 16.0, 16.0), 3.0, t.sel);
    for n in 0..5 {
        fill(at(6.0, 29.0 + n as f32 * 20.0, 8.0, 8.0), 2.0, if n == 0 { Color32::WHITE } else { t.rail_ink });
    }
    fill(at(24.0, 18.0, 34.0, 9.0), 4.5, t.field);
    ball(61.0, 18.0, 9.0, t.button);
    for n in 0..9 {
        let (x, y) = (if (2..6).contains(&n) { 32.0 } else { 25.0 }, 34.0 + n as f32 * 15.0);
        ball(x, y, 8.0, COLOURS[[2, 5, 4, 6, 3, 1, 0, 2, 4][n]]);
        fill(at(x + 11.0, y + 2.0, [26.0, 22.0, 24.0, 18.0, 25.0, 20.0, 28.0, 21.0, 24.0][n], 4.0), 2.0, ink);
    }
    fill(at(82.0, 21.0, 60.0, 6.0), 3.0, ink);
    for n in 0..3 {
        let x = 82.0 + n as f32 * 78.0;
        fill(at(x, 38.0, 72.0, 24.0), 5.0, t.card());
        ball(x + 5.0, 43.0, 14.0, COLOURS[[2, 5, 4][n]]);
        fill(at(x + 24.0, 45.0, 34.0, 4.0), 2.0, ink);
        fill(at(x + 24.0, 53.0, 24.0, 3.0), 1.5, t.sub);
    }
    for n in 0..6 {
        let (x, y) = (82.0 + (n % 3) as f32 * 78.0, 72.0 + (n / 3) as f32 * 60.0);
        fill(at(x, y, 72.0, 54.0), 5.0, t.card());
        photo(at(x, y, 72.0, 37.0), n);
        fill(at(x + 6.0, y + 44.0, 38.0, 4.0), 2.0, ink);
    }
}
