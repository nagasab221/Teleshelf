//! Colours, text and icons.

use eframe::egui::{self, Align2, Color32, FontData, FontDefinitions, FontFamily, FontId, Mesh, Painter, Pos2, Rect, Shape, Stroke, pos2, vec2};
use std::collections::HashMap;
use std::sync::{Arc, OnceLock};

#[derive(Clone, Copy, PartialEq)]
pub struct Th {
    pub dark: bool,
    pub bg: Color32,
    pub rail: Color32,
    pub rail_ink: Color32,
    pub rail_on: Color32,
    /// The bar on top of the window.
    pub bar: Color32,
    pub bar_ink: Color32,
    pub side: Color32,
    /// Behind the bubbles.
    pub chat: Color32,
    /// What the chat's background turns into further down.
    pub chat_end: Color32,
    pub bubble: Color32,
    /// The bar under the header.
    pub strip: Color32,
    pub sel: Color32,
    pub sel_ink: Color32,
    /// Small words on a bubble, and ticks.
    pub bubble_sub: Color32,
    pub bubble_link: Color32,
    /// A chosen bubble or line.
    pub mark: Color32,
    pub accent: Color32,
    pub link: Color32,
    pub button: Color32,
    pub soft: Color32,
    pub ink: Color32,
    pub sub: Color32,
    pub line: Color32,
    pub field: Color32,
    pub warn: Color32,
    pub danger: Color32,
    pub menu: Color32,
}

const fn c(x: u32) -> Color32 {
    Color32::from_rgb((x >> 16) as u8, (x >> 8) as u8, x as u8)
}

pub const DARK: Th = Th {
    dark: true,
    bar: c(0x242f3d),
    bar_ink: c(0x8b9bab),
    bg: c(0x17212b),
    rail: c(0x0e1621),
    rail_ink: c(0x768c9e),
    rail_on: c(0x5eb5f7),
    side: c(0x17212b),
    chat: c(0x0e1621),
    chat_end: c(0x111c29),
    bubble: c(0x2b5278),
    bubble_sub: c(0xa3c4e2),
    bubble_link: c(0x8fd0ff),
    strip: c(0x17212b),
    sel: c(0x2b5278),
    sel_ink: c(0xc3dbef),
    mark: c(0x3d6f9e),
    accent: c(0x5eb5f7),
    link: c(0x6ab7f2),
    button: c(0x4082bc),
    soft: c(0x242f3d),
    ink: c(0xf5f5f5),
    sub: c(0x8295a7),
    line: c(0x101921),
    field: c(0x242f3d),
    warn: c(0xf5b07a),
    danger: c(0xec7b78),
    menu: c(0x1b2734),
};

pub const LIGHT: Th = Th {
    dark: false,
    bar: c(0xe9edf0),
    bar_ink: c(0x5f6c77),
    bg: c(0xffffff),
    rail: c(0x34475a),
    rail_ink: c(0xaabccb),
    rail_on: c(0xffffff),
    side: c(0xffffff),
    chat: c(0xb9d3e6),
    chat_end: c(0xd3e3d2),
    bubble: c(0xeaffd9),
    bubble_sub: c(0x4b7a45),
    bubble_link: c(0x2f8a3c),
    strip: c(0xffffff),
    sel: c(0x3a86bd),
    sel_ink: c(0xe6f2fb),
    mark: c(0xc4e8b4),
    accent: c(0x3390d3),
    link: c(0x1c74ae),
    button: c(0x2f80b9),
    soft: c(0xf1f3f5),
    ink: c(0x101518),
    sub: c(0x6a747c),
    line: c(0xe3e8ec),
    field: c(0xf1f3f5),
    warn: c(0xa65312),
    danger: c(0xc93a34),
    menu: c(0xffffff),
};

/// For screens that are truly black where nothing is drawn.
const BLACK: Th = Th {
    dark: true,
    bar: c(0x0b0d10),
    bar_ink: c(0x858d96),
    bg: c(0x000000),
    rail: c(0x000000),
    rail_ink: c(0x7b848e),
    rail_on: c(0x64b5f6),
    side: c(0x07090b),
    chat: c(0x000000),
    chat_end: c(0x000000),
    bubble: c(0x1f3d5a),
    bubble_sub: c(0x9dbfdd),
    bubble_link: c(0x8fd0ff),
    strip: c(0x07090b),
    sel: c(0x1f4a70),
    sel_ink: c(0xc3dbef),
    mark: c(0x35648f),
    accent: c(0x64b5f6),
    link: c(0x6ab7f2),
    button: c(0x3b7ab3),
    soft: c(0x1a1e23),
    ink: c(0xf2f3f5),
    sub: c(0x848d97),
    line: c(0x1b1f24),
    field: c(0x15181c),
    warn: c(0xf5b07a),
    danger: c(0xec7b78),
    menu: c(0x101317),
};

/// After Catppuccin Mocha.
const MOCHA: Th = Th {
    dark: true,
    bar: c(0x181825),
    bar_ink: c(0x9399b2),
    bg: c(0x1e1e2e),
    rail: c(0x11111b),
    rail_ink: c(0x8a90ab),
    rail_on: c(0xcba6f7),
    side: c(0x1e1e2e),
    chat: c(0x14141f),
    chat_end: c(0x1b1a2a),
    bubble: c(0x46407a),
    bubble_sub: c(0xc2b8ea),
    bubble_link: c(0xdcc8fb),
    strip: c(0x1e1e2e),
    sel: c(0x4a4380),
    sel_ink: c(0xdcd3f7),
    mark: c(0x6057a0),
    accent: c(0xcba6f7),
    link: c(0xb4a5f8),
    button: c(0x7e63c4),
    soft: c(0x313244),
    ink: c(0xe3e8fa),
    sub: c(0x9ca2bc),
    line: c(0x15151f),
    field: c(0x2a2b3c),
    warn: c(0xfab387),
    danger: c(0xf38ba8),
    menu: c(0x252536),
};

/// Like a page read by a lamp.
const SEPIA: Th = Th {
    dark: true,
    bar: c(0x1f1c15),
    bar_ink: c(0x9a9285),
    bg: c(0x1a1712),
    rail: c(0x0f0d0a),
    rail_ink: c(0x8d8576),
    rail_on: c(0xe0a86e),
    side: c(0x1a1712),
    chat: c(0x0f0d0a),
    chat_end: c(0x16130e),
    bubble: c(0x4a3620),
    bubble_sub: c(0xd2b595),
    bubble_link: c(0xf0c594),
    strip: c(0x1a1712),
    sel: c(0x523b22),
    sel_ink: c(0xead6bf),
    mark: c(0x70512e),
    accent: c(0xd79d64),
    link: c(0xdba56f),
    button: c(0x96683a),
    soft: c(0x2b2720),
    ink: c(0xefeae0),
    sub: c(0x9a9285),
    line: c(0x29251d),
    field: c(0x27231c),
    warn: c(0xe0b060),
    danger: c(0xe58a7c),
    menu: c(0x211e17),
};

const PAPER: Th = Th {
    dark: false,
    bar: c(0xe9e1d1),
    bar_ink: c(0x6e6350),
    bg: c(0xfbf7ee),
    rail: c(0x4c3f2f),
    rail_ink: c(0xc6b89f),
    rail_on: c(0xffffff),
    side: c(0xfbf7ee),
    chat: c(0xe6dac2),
    chat_end: c(0xefe6d3),
    bubble: c(0xfffbf0),
    bubble_sub: c(0x8a7048),
    bubble_link: c(0x9a5f22),
    strip: c(0xfbf7ee),
    sel: c(0xa8713a),
    sel_ink: c(0xfaeedd),
    mark: c(0xf0dcb8),
    accent: c(0xb87a3c),
    link: c(0x945a1e),
    button: c(0x9f6730),
    soft: c(0xf1ead9),
    ink: c(0x2a241a),
    sub: c(0x766b57),
    line: c(0xe8dfcc),
    field: c(0xf1ead9),
    warn: c(0xa65312),
    danger: c(0xb93a30),
    menu: c(0xfffcf5),
};

/// Colours to choose instead of the theme's own: a light and a strong one.
pub const ACCENTS: [(&str, Color32, Color32); 7] = [
    ("Blue", c(0x64b5f6), c(0x3a7dba)),
    ("Teal", c(0x5fd0c5), c(0x21857d)),
    ("Green", c(0x82d28f), c(0x3b8a4c)),
    ("Orange", c(0xf4ab6a), c(0xb0672a)),
    ("Red", c(0xf28b87), c(0xb84c4c)),
    ("Pink", c(0xf29cc8), c(0xb14e83)),
    ("Violet", c(0xbfa2f5), c(0x7b5fc4)),
];

/// The colours of a theme, with an accent of its own or another.
pub fn colours(theme: crate::home::Theme, accent: u8) -> Th {
    use crate::home::Theme;
    let t = match theme {
        Theme::Night => DARK,
        Theme::Black => BLACK,
        Theme::Mocha => MOCHA,
        Theme::Sepia => SEPIA,
        Theme::Day => LIGHT,
        Theme::Paper => PAPER,
    };
    let Some((_, pale, strong)) = (accent as usize).checked_sub(1).and_then(|n| ACCENTS.get(n)).copied() else { return t };
    let (w, b) = (Color32::WHITE, Color32::BLACK);
    if t.dark {
        let at = t.side;
        Th { rail_on: pale, accent: pale, link: pale, button: strong, sel: mix(at, strong, 0.60), sel_ink: mix(pale, w, 0.62), bubble: mix(at, strong, 0.55), bubble_sub: mix(pale, w, 0.40), bubble_link: mix(pale, w, 0.25), mark: mix(at, strong, 0.82), ..t }
    } else {
        let deep = mix(strong, b, 0.12);
        Th { accent: strong, link: deep, button: strong, sel: strong, sel_ink: mix(pale, w, 0.75), bubble: mix(t.bg, pale, 0.20), bubble_sub: mix(strong, b, 0.22), bubble_link: deep, mark: mix(t.bg, pale, 0.50), chat: mix(t.bg, pale, 0.42), chat_end: mix(t.bg, pale, 0.24), ..t }
    }
}

pub fn of(s: &crate::home::Settings) -> Th {
    colours(s.theme(), s.accent)
}

/// What a folder can be coloured with.
pub const COLOURS: [Color32; 8] = [c(0x3f8fd2), c(0xd9605c), c(0x46a35e), c(0x8a6fd1), c(0xd98032), c(0x5b86a6), c(0xcf5f94), c(0x75848f)];

impl Th {
    /// Behind settings and the setup, where no chat is.
    pub fn page(&self) -> Color32 {
        if self.dark { self.chat } else { mix(self.bg, self.ink, 0.04) }
    }
    /// A card in the cloud look, and the line around it.
    pub fn card(&self) -> Color32 {
        if self.dark { self.menu } else { self.bg }
    }
    pub fn edge(&self) -> Color32 {
        if self.dark { mix(self.soft, self.menu, 0.2) } else { mix(self.line, self.sub, 0.06) }
    }
    /// A chosen line in a list.
    pub fn pick(&self) -> Color32 {
        mix(self.bg, self.accent, if self.dark { 0.26 } else { 0.20 })
    }
    /// The same colours, for what stands on a bubble.
    pub fn on_bubble(&self) -> Th {
        Th { sub: self.bubble_sub, link: self.bubble_link, ..*self }
    }
}

pub fn mix(a: Color32, b: Color32, t: f32) -> Color32 {
    let m = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    Color32::from_rgba_premultiplied(m(a.r(), b.r()), m(a.g(), b.g()), m(a.b(), b.b()), m(a.a(), b.a()))
}

impl Th {
    pub fn hover(&self, over: Color32) -> Color32 {
        mix(over, if self.dark { Color32::WHITE } else { Color32::BLACK }, 0.05)
    }
    /// Words on the accent colour.
    pub const ON: Color32 = Color32::WHITE;
}

// ---- text ----

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum W {
    /// Normal, half bold, bold.
    N,
    M,
    B,
}

pub fn font(size: f32, w: W) -> FontId {
    FontId::new(
        size,
        match w {
            W::N => FontFamily::Proportional,
            W::M => FontFamily::Name("half".into()),
            W::B => FontFamily::Name("bold".into()),
        },
    )
}

pub fn install(ctx: &egui::Context) {
    let mut f = FontDefinitions::default();
    let base = f.families[&FontFamily::Proportional].clone();
    for (name, family, file) in [
        ("os", FontFamily::Proportional, &include_bytes!("../../assets/OpenSans-Regular.ttf")[..]),
        ("os-half", FontFamily::Name("half".into()), &include_bytes!("../../assets/OpenSans-SemiBold.ttf")[..]),
        ("os-bold", FontFamily::Name("bold".into()), &include_bytes!("../../assets/OpenSans-Bold.ttf")[..]),
    ] {
        let d = FontData::from_static(file);
        f.font_data.insert(name.into(), Arc::new(d));
        f.families.insert(family, std::iter::once(name.to_string()).chain(base.iter().cloned()).collect());
    }
    ctx.set_fonts(f);
}

pub fn style(ctx: &egui::Context, t: &Th) {
    ctx.set_theme(if t.dark { egui::Theme::Dark } else { egui::Theme::Light });
    ctx.all_styles_mut(|s| {
        s.interaction.tooltip_delay = 0.45;
        s.interaction.selectable_labels = false;
        s.spacing.scroll = egui::style::ScrollStyle::floating();
        s.spacing.item_spacing = vec2(0.0, 0.0);
        s.spacing.menu_margin = egui::Margin::same(5);
        for (style, size) in [(egui::TextStyle::Body, 13.0), (egui::TextStyle::Button, 13.0), (egui::TextStyle::Small, 12.0), (egui::TextStyle::Heading, 18.0)] {
            s.text_styles.insert(style, font(size, W::N));
        }
        let v = &mut s.visuals;
        v.dark_mode = t.dark;
        v.panel_fill = t.bg;
        v.window_fill = t.menu;
        v.window_stroke = Stroke::new(1.0, t.line);
        v.window_corner_radius = 10.0.into();
        v.menu_corner_radius = 9.0.into();
        v.popup_shadow = egui::Shadow { offset: [0, 4], blur: 18, spread: 0, color: Color32::from_black_alpha(if t.dark { 110 } else { 50 }) };
        v.override_text_color = Some(t.ink);
        v.extreme_bg_color = t.field;
        v.text_edit_bg_color = Some(Color32::TRANSPARENT);
        v.selection.bg_fill = mix(t.button, t.side, 0.25);
        v.selection.stroke = Stroke::new(1.0, t.accent);
        v.text_cursor.stroke = Stroke::new(1.6, t.accent);
        v.hyperlink_color = t.link;
        for w in [&mut v.widgets.inactive, &mut v.widgets.hovered, &mut v.widgets.active, &mut v.widgets.open] {
            w.bg_fill = mix(t.sub, t.side, 0.45);
            w.fg_stroke.color = t.ink;
        }
    });
}

/// One line, shortened to `max`. Returns where it is.
#[allow(clippy::too_many_arguments)]
pub fn text(p: &Painter, at: Pos2, align: Align2, s: &str, size: f32, w: W, color: Color32, max: f32) -> Rect {
    let g = line(p, s, size, w, color, max);
    let r = align.anchor_size(at, g.size());
    p.galley(r.min, g, color);
    r
}

pub fn line(p: &Painter, s: &str, size: f32, w: W, color: Color32, max: f32) -> Arc<egui::Galley> {
    // Names may hold anything.
    let clean = if s.contains(char::is_control) { s.replace(char::is_control, " ") } else { s.to_string() };
    if right_to_left(&clean) {
        return ordered(p, &clean, font(size, w), color, max);
    }
    let mut job = egui::text::LayoutJob::simple_singleline(clean, font(size, w), color);
    job.wrap = egui::text::TextWrapping { max_width: max.max(1.0), max_rows: 1, break_anywhere: true, overflow_character: Some('…') };
    p.layout_job(job)
}

/// Whether there are Hebrew, Arabic or similar letters in it.
pub fn right_to_left(s: &str) -> bool {
    s.chars().any(|c| matches!(c as u32, 0x590..=0x8ff | 0xfb1d..=0xfdff | 0xfe70..=0xfeff | 0x10800..=0x10fff | 0x1e800..=0x1efff))
}

/// Shortened at its real end, then put in the order it's seen in.
fn ordered(p: &Painter, s: &str, f: FontId, color: Color32, max: f32) -> Arc<egui::Galley> {
    let lay = |s: &str| p.layout_job(egui::text::LayoutJob::simple_singleline(in_order(s), f.clone(), color));
    let whole = lay(s);
    if whole.size().x <= max {
        return whole;
    }
    let ends: Vec<usize> = s.char_indices().map(|c| c.0).collect();
    let (mut low, mut high) = (0, ends.len() - 1);
    while low < high {
        let mid = (low + high).div_ceil(2);
        if lay(&format!("{}…", s[..ends[mid]].trim_end())).size().x <= max { low = mid } else { high = mid - 1 }
    }
    lay(&format!("{}…", s[..ends[low]].trim_end()))
}

/// The words in the order they're seen in, for scripts that go from right to
/// left: egui puts all of them from left to right.
fn in_order(text: &str) -> String {
    let info = unicode_bidi::BidiInfo::new(text, Some(unicode_bidi::Level::ltr()));
    let mut out = String::with_capacity(text.len());
    for para in &info.paragraphs {
        let (levels, runs) = info.visual_runs(para, para.range.clone());
        for r in runs {
            let part = &text[r.clone()];
            if levels[r.start].is_ltr() {
                out.push_str(part);
                continue;
            }
            // Letters stay as they are: those are turned around with their
            // shapes.
            let mut words: Vec<&str> = vec![];
            let mut from = 0;
            let mut was = None;
            for (i, c) in part.char_indices() {
                // Marks belong to the letter before them.
                let word = c.is_alphabetic() || !c.is_ascii() && !c.is_whitespace() && !"«»،؛؟…".contains(c);
                if was.is_some_and(|w| w != word || !word) {
                    words.push(&part[from..i]);
                    from = i;
                }
                was = Some(word);
            }
            words.push(&part[from..]);
            for w in words.iter().rev() {
                out.push_str(match *w {
                    "(" => ")",
                    ")" => "(",
                    "[" => "]",
                    "]" => "[",
                    "«" => "»",
                    "»" => "«",
                    w => w,
                });
            }
        }
    }
    out
}

/// As many lines as it takes.
pub fn para(p: &Painter, at: Pos2, s: &str, size: f32, w: W, color: Color32, width: f32) -> Rect {
    let mut job = egui::text::LayoutJob::simple(s.into(), font(size, w), color, width);
    job.sections.iter_mut().for_each(|x| x.format.line_height = Some((size * 1.4).round()));
    let g = p.layout_job(job);
    let r = Rect::from_min_size(at, g.size());
    p.galley(at, g, color);
    r
}

// ---- icons ----

macro_rules! icons {
    ($($name:ident $d:literal)*) => {
        #[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
        #[allow(clippy::upper_case_acronyms)]
        pub enum Ic { $($name),* }
        impl Ic {
            fn path(self) -> &'static str { match self { $(Ic::$name => $d),* } }
        }
    };
}

icons! {
    All "M4 5h16M4 12h16M4 19h16"
    Film "M4 5h16v14H4zM8 5v14M16 5v14M4 9.5h4M4 14.5h4M16 9.5h4M16 14.5h4"
    Photo "M4 5h16v14H4zM4 16l5-5 4 4 3-3 4 4M15.5 9h.01"
    Doc "M6 3h8l4 4v14H6zM14 3v4h4M9 12h6M9 16h6"
    Music "M9 18V6l10-2v12M9 18a2.5 2.5 0 1 1-5 0a2.5 2.5 0 0 1 5 0M19 16a2.5 2.5 0 1 1-5 0a2.5 2.5 0 0 1 5 0"
    Pack "M4 8l8-4 8 4v8l-8 4-8-4zM4 8l8 4 8-4M12 12v8"
    Drop "M5 13h4l1.500 3h3L15 13h4M5 13l2-8h10l2 8v6H5z"
    Trash "M5 7h14M10 4h4M7 7l1 13h8l1-13"
    Gear "M5 7h9M18 7h1M5 17h1M10 17h9M16 5v4M8 15v4"
    Cap "M3 9l9-4 9 4-9 4zM7 11v5c3 2 7 2 10 0v-5"
    Up "M12 19V6M6.500 11.500L12 6l5.500 5.500"
    Down "M12 5v13M6.5 12.500L12 18l5.500-5.500"
    Folder "M3 6h6l2 2h10v11H3z"
    Clip "M20 11l-8.500 8.500a5 5 0 0 1-7-7L13 4a3.400 3.400 0 0 1 4.800 4.800L9.500 17a1.700 1.700 0 0 1-2.400-2.400L14.500 7"
    Search "M11 4a7 7 0 1 0 0 14a7 7 0 0 0 0-14M16 16l5 5"
    Close "M6 6l12 12M18 6L6 18"
    Back "M19 12H5M11 6l-6 6 6 6"
    Move "M4 12h15M13 6l6 6-6 6"
    Chat "M4 5h16v11H11l-4 4v-4H4z"
    List "M9 6h11M9 12h11M9 18h11M4.500 6h.01M4.500 12h.01M4.500 18h.01"
    Wall "M4 4h7v7H4zM13 4h7v7h-7zM4 13h7v7H4zM13 13h7v7h-7z"
    Info "M12 3.500a8.500 8.500 0 1 0 0 17a8.500 8.500 0 0 0 0-17M12 11v5.500M12 7.700h.01"
    Dots "M12 5h.01M12 12h.01M12 19h.01"
    Pin "M9 4h6l-1 6 3 3H7l3-3zM12 13v7"
    Pen "M5 19l1-4L16 5l3 3L9 18zM14 7l3 3"
    Undo "M9 7L4.500 11.500 9 16M5 11.500h9a5 5 0 0 1 0 10h-2"
    Retry "M19 12a7 7 0 1 1-2.200-5.100M19 4v4h-4"
    Sync "M5 12a7 7 0 0 1 12.200-4.700M19 4v4h-4M19 12a7 7 0 0 1-12.200 4.700M5 20v-4h4"
    Sort "M7.500 5v14M4 15.500L7.500 19l3.500-3.500M13.500 7H20M13.500 12h4.500M13.500 17h2.500"
    Before "M18 6v12l-9-6zM6 6v12"
    After "M6 6v12l9-6zM18 6v12"
    Screen "M4 5h16v11H4zM9 20h6M12 16v4"
    Get "M7 16.500a4 4 0 0 1-.5-8A5.500 5.500 0 0 1 17 8a4.200 4.200 0 0 1 1.500 8M12 11.500v9M9 17.500l3 3 3-3"
    Cloud "M7 18a4 4 0 0 1-.5-8A5.500 5.500 0 0 1 17 9.500a4.200 4.200 0 0 1 0 8.500z"
    Key "M9.500 10.500a4 4 0 1 0 0 .1M9.500 10.500H20M17 10.500v3.500"
    Copy "M9 9h11v11H9zM15 9V4H4v11h5"
    Lock "M6 11h12v9H6zM8.500 11V8a3.500 3.500 0 0 1 7 0v3M12 14.500v2"
    Unlock "M6 11h12v9H6zM8.500 11V7a3.500 3.500 0 0 1 6.800-1.200M12 14.500v2"
    Plane "M21 4L3 11.500l6.500 2.500L12 20.500zM9.500 14L21 4"
    Link "M10 14l4-4M8 11l-2 2a3.500 3.500 0 0 0 5 5l2-2M16 13l2-2a3.500 3.500 0 0 0-5-5l-2 2"
    Eye "M2.500 12C5 7.500 8.500 5.500 12 5.500S19 7.500 21.500 12C19 16.500 15.500 18.500 12 18.500S5 16.500 2.500 12M12 9a3 3 0 1 0 0 6a3 3 0 0 0 0-6"
    Sun "M12 8a4 4 0 1 0 0 8a4 4 0 0 0 0-8M12 3v1.500M12 19.500V21M3 12h1.500M19.500 12H21M5.600 5.600l1 1M17.400 17.400l1 1M5.600 18.400l1-1M17.400 6.600l1-1"
    Moon "M19 14.500A7.500 7.500 0 0 1 9.500 5a7.500 7.500 0 1 0 9.500 9.500"
    Plus "M12 5v14M5 12h14"
    Next "M9 5l7 7-7 7"
    Prev "M15 5l-7 7 7 7"
    Code "M8 7l-5 5 5 5M16 7l5 5-5 5M13.500 5l-3 14"
    Book "M4 5c3-1 6-1 8 1 2-2 5-2 8-1v13c-3-1-6-1-8 1-2-2-5-2-8-1zM12 6v13"
    Game "M7 8h10a4 4 0 0 1 4 4.500l-.5 3a2.500 2.500 0 0 1-4.500 1L14.500 15h-5L8 16.500a2.500 2.500 0 0 1-4.500-1L3 12.500A4 4 0 0 1 7 8M8 10.500v3M6.500 12h3M16 11h.01M17.500 13h.01"
    Heart "M12 20C5 15 3.500 11.500 4 8.500 4.700 5 9.500 4 12 7.500 14.500 4 19.300 5 20 8.500 20.500 11.500 19 15 12 20"
    Star "M12 4l2.500 5.300 5.700.7-4.200 4 1.100 5.700L12 16.900 6.900 19.700 8 14 3.800 10l5.700-.7z"
    Work "M4 8h16v11H4zM9 8V5h6v3M4 13h16"
    Home "M4 11l8-7 8 7M6 10v9h12v-9M10 19v-5h4v5"
    Pause "M9 6v12M15 6v12"
    Resume "M8 5.500l10.500 6.500L8 18.500z"
    Clock "M12 4a8 8 0 1 0 0 16a8 8 0 0 0 0-16M12 8v4l3 2"
    Menu "M4 7h16M4 12h16M4 17h16"
    Chevron "M5 9l7 7 7-7"
    Warn "M12 4l9 16H3zM12 10v4.500M12 17h.01"
    Sound "M4 10v4h4l5 4V6L8 10zM16 9.500a4 4 0 0 1 0 5M18.500 7a8 8 0 0 1 0 10"
    Mute "M4 10v4h4l5 4V6L8 10zM16.500 9.500l5 5M21.500 9.500l-5 5"
    Month "M4 6h16v14H4zM4 10.500h16M8 3.500v4M16 3.500v4"
    Person "M12 4a4 4 0 1 0 0 8a4 4 0 0 0 0-8M4.500 20c0-4 3.300-6 7.500-6s7.500 2 7.500 6"
    Full "M4 9V4h5M15 4h5v5M20 15v5h-5M9 20H4v-5"
}

/// The pictures to choose from for a folder. The order is kept in the list.
pub const FOLDER_ICONS: [Ic; 16] = [Ic::Folder, Ic::Film, Ic::Photo, Ic::Doc, Ic::Music, Ic::Pack, Ic::Cap, Ic::Drop, Ic::Code, Ic::Book, Ic::Game, Ic::Heart, Ic::Star, Ic::Work, Ic::Home, Ic::Cloud];

/// Draws an icon into a square of `size` around `at`.
pub fn icon(p: &Painter, i: Ic, at: Pos2, size: f32, color: Color32) {
    icon_w(p, i, at, size, 1.8, color);
}

pub fn icon_w(p: &Painter, i: Ic, at: Pos2, size: f32, width: f32, color: Color32) {
    static ALL: OnceLock<parking_lot::Mutex<HashMap<Ic, Arc<Vec<Vec<Pos2>>>>>> = OnceLock::new();
    let lines = ALL.get_or_init(Default::default).lock().entry(i).or_insert_with(|| Arc::new(trace(i.path()))).clone();
    let k = size / 24.0;
    let s = Stroke::new((width * k).max(1.1), color);
    for l in lines.iter() {
        let pts: Vec<Pos2> = l.iter().map(|q| at + (*q - pos2(12.0, 12.0)) * k).collect();
        let round = s.width / 2.0;
        if pts.len() == 1 {
            p.circle_filled(pts[0], round * 1.35, color);
            continue;
        }
        let closed = pts.len() > 2 && pts[0].distance(pts[pts.len() - 1]) < 0.01;
        if closed {
            p.add(Shape::closed_line(pts[..pts.len() - 1].to_vec(), s));
        } else {
            for q in [pts[0], pts[pts.len() - 1]] {
                p.circle_filled(q, round * 0.95, color);
            }
            p.add(Shape::line(pts, s));
        }
    }
}

/// The background of a chat: little drawings on a soft change of colours.
pub fn paper(ui: &egui::Ui, r: Rect, t: &Th) {
    let p = ui.painter().with_clip_rect(r.intersect(ui.clip_rect()));
    fade(&p, r, t.chat, t.chat_end);
    let k = p.pixels_per_point();
    // Drawn once for each window and size of its pixels.
    let id = egui::Id::unique(("paper", k.to_bits()));
    let tex = ui.ctx().data(|d| d.get_temp::<egui::TextureHandle>(id)).unwrap_or_else(|| {
        let o = egui::TextureOptions { wrap_mode: egui::TextureWrapMode::Repeat, ..egui::TextureOptions::LINEAR };
        let x = ui.ctx().load_texture("paper", doodles((TILE * k).round() as usize), o);
        ui.ctx().data_mut(|d| d.insert_temp(id, x.clone()));
        x
    });
    let color = if t.dark { t.accent.gamma_multiply(0.075) } else { mix(t.accent, t.bubble_sub, 0.6).gamma_multiply(0.14) };
    let uv = Rect::from_min_size(Pos2::ZERO, r.size() / TILE);
    p.add(egui::epaint::RectShape::filled(r, 0.0, color).with_texture(tex.id(), uv));
}

const TILE: f32 = 480.0;

/// One tile of them, white on nothing, `n` pixels wide. Fits to itself on all
/// sides.
fn doodles(n: usize) -> egui::ColorImage {
    const ALL: [Ic; 22] = [Ic::Photo, Ic::Key, Ic::Cloud, Ic::Heart, Ic::Doc, Ic::Star, Ic::Music, Ic::Pack, Ic::Moon, Ic::Clip, Ic::Book, Ic::Film, Ic::Chat, Ic::Game, Ic::Home, Ic::Sun, Ic::Folder, Ic::Cap, Ic::Eye, Ic::Work, Ic::Pin, Ic::Drop];
    const ACROSS: usize = 9;
    let k = n as f32 / TILE;
    let step = n as f32 / ACROSS as f32;
    let mut a = vec![0f32; n * n];
    for y in 0..ACROSS {
        for x in 0..ACROSS {
            // The same every time, but without an order to see.
            let mut h = (x as u32 + 1).wrapping_mul(0x9E37_79B1) ^ (y as u32 + 7).wrapping_mul(0x85EB_CA77);
            h = (h ^ h >> 15).wrapping_mul(0x2C1B_3C6D);
            h ^= h >> 12;
            let part = |k: u32| (h >> k & 0xff) as f32 / 255.0 - 0.5;
            let at = pos2((x as f32 + if y % 2 == 0 { 0.25 } else { 0.75 }) * step + part(0) * 12.0 * k, (y as f32 + 0.5) * step + part(8) * 12.0 * k);
            let turn = egui::emath::Rot2::from_angle(part(20) * 1.1);
            let size = (26.0 + part(16) * 9.0) * k / 24.0;
            for l in trace(ALL[(x * 7 + y * 5) % ALL.len()].path()) {
                let l: Vec<Pos2> = l.iter().map(|q| at + turn * ((*q - pos2(12.0, 12.0)) * size)).collect();
                for w in l.windows(2).chain(if l.len() == 1 { Some(&l[..]) } else { None }) {
                    stroke(&mut a, n, w[0], w[w.len() - 1], 0.75 * k);
                }
            }
        }
    }
    egui::ColorImage::new([n, n], a.iter().map(|v| Color32::from_white_alpha((v * 255.0) as u8)).collect())
}

/// A line of some thickness into a picture that goes on at its other side.
fn stroke(a: &mut [f32], n: usize, from: Pos2, to: Pos2, half: f32) {
    let r = Rect::from_two_pos(from, to).expand(half + 1.0);
    let d = to - from;
    for y in r.top().floor() as i32..=r.bottom().ceil() as i32 {
        for x in r.left().floor() as i32..=r.right().ceil() as i32 {
            let v = pos2(x as f32 + 0.5, y as f32 + 0.5) - from;
            let along = if d.length_sq() > 0.0 { (v.dot(d) / d.length_sq()).clamp(0.0, 1.0) } else { 0.0 };
            let cover = (half + 0.5 - (v - d * along).length()).clamp(0.0, 1.0);
            let p = &mut a[y.rem_euclid(n as i32) as usize * n + x.rem_euclid(n as i32) as usize];
            *p = p.max(cover);
        }
    }
}

/// A chat bubble. The last one of several has a little tail.
pub fn bubble(p: &Painter, r: Rect, fill: Color32, tail: bool) {
    const R: u8 = 12;
    p.rect_filled(r, egui::CornerRadius { nw: R, ne: R, sw: R, se: if tail { 0 } else { R } }, fill);
    if tail {
        let (a, b, c) = (r.right_bottom() - vec2(0.0, 11.0), r.right_bottom() - vec2(-0.5, 2.5), r.right_bottom() + vec2(7.0, 0.0));
        let l: Vec<Pos2> = (0..=8).map(|i| i as f32 / 8.0).map(|t| (a.to_vec2() * (1.0 - t) * (1.0 - t) + b.to_vec2() * 2.0 * t * (1.0 - t) + c.to_vec2() * t * t).to_pos2()).collect();
        let mut m = Mesh::default();
        m.colored_vertex(r.right_bottom() - vec2(0.5, 0.0), fill);
        l.iter().for_each(|q| m.colored_vertex(*q, fill));
        (1..=8).for_each(|i| m.add_triangle(0, i, i + 1));
        p.add(m);
        p.add(Shape::line(l, Stroke::new(0.7, fill)));
    }
}

/// Turns the path of a drawing into lines.
fn trace(d: &str) -> Vec<Vec<Pos2>> {
    let mut out: Vec<Vec<Pos2>> = vec![];
    let b = d.as_bytes();
    let mut i = 0;
    let (mut cmd, mut at, mut start, mut ctrl) = (b'M', Pos2::ZERO, Pos2::ZERO, Pos2::ZERO);
    let num = |i: &mut usize| -> f32 {
        while b[*i] == b' ' || b[*i] == b',' {
            *i += 1;
        }
        let from = *i;
        let mut dot = false;
        while *i < b.len() && (b[*i].is_ascii_digit() || (b[*i] == b'.' && !dot) || (b[*i] == b'-' && *i == from)) {
            dot |= b[*i] == b'.';
            *i += 1;
        }
        d[from..*i].parse().expect("a number")
    };
    // The flags of an arc may stand right before the next number.
    while i < b.len() {
        if b[i] == b' ' {
            i += 1;
            continue;
        }
        if b[i].is_ascii_alphabetic() {
            cmd = b[i];
            i += 1;
        }
        let rel = cmd.is_ascii_lowercase();
        let base = if rel { at.to_vec2() } else { vec2(0.0, 0.0) };
        let curve = |out: &mut Vec<Vec<Pos2>>, from: Pos2, a: Pos2, b: Pos2, to: Pos2| {
            let l = out.last_mut().expect("begun");
            for n in 1..=12 {
                let t = n as f32 / 12.0;
                let u = 1.0 - t;
                l.push(pos2(u * u * u * from.x + 3.0 * u * u * t * a.x + 3.0 * u * t * t * b.x + t * t * t * to.x, u * u * u * from.y + 3.0 * u * u * t * a.y + 3.0 * u * t * t * b.y + t * t * t * to.y));
            }
        };
        match cmd.to_ascii_lowercase() {
            b'm' => {
                at = pos2(num(&mut i), num(&mut i)) + base;
                start = at;
                out.push(vec![at]);
                cmd = if rel { b'l' } else { b'L' };
                continue;
            }
            b'z' => {
                at = start;
                out.last_mut().expect("begun").push(at);
                continue;
            }
            b'h' => at.x = num(&mut i) + base.x,
            b'v' => at.y = num(&mut i) + base.y,
            b'l' => at = pos2(num(&mut i), num(&mut i)) + base,
            b'c' => {
                let (p1, p2, to) = (pos2(num(&mut i), num(&mut i)) + base, pos2(num(&mut i), num(&mut i)) + base, pos2(num(&mut i), num(&mut i)) + base);
                curve(&mut out, at, p1, p2, to);
                ctrl = p2;
                at = to;
                continue;
            }
            b's' => {
                let (p2, to) = (pos2(num(&mut i), num(&mut i)) + base, pos2(num(&mut i), num(&mut i)) + base);
                let p1 = at + (at - ctrl);
                curve(&mut out, at, p1, p2, to);
                ctrl = p2;
                at = to;
                continue;
            }
            b'a' => {
                let r = num(&mut i);
                let _ = (num(&mut i), num(&mut i));
                let (large, sweep) = (num(&mut i) > 0.5, num(&mut i) > 0.5);
                let to = pos2(num(&mut i), num(&mut i)) + base;
                arc(out.last_mut().expect("begun"), at, to, r, large, sweep);
                at = to;
                continue;
            }
            c => unreachable!("{}", c as char),
        }
        out.last_mut().expect("begun").push(at);
    }
    // A dot is a line of no length.
    for l in &mut out {
        if l.len() == 2 && l[0].distance(l[1]) < 0.1 {
            l.truncate(1);
        }
    }
    out
}

fn arc(l: &mut Vec<Pos2>, from: Pos2, to: Pos2, r: f32, large: bool, sweep: bool) {
    let half = (to - from) / 2.0;
    let d = half.length();
    let r = r.max(d);
    let off = (r * r - d * d).max(0.0).sqrt() * if large == sweep { -1.0 } else { 1.0 };
    let side = if d > 0.0 { vec2(-half.y, half.x) / d } else { vec2(0.0, 0.0) };
    let mid = from + half + side * -off * -1.0;
    let (a, b) = ((from - mid).angle(), (to - mid).angle());
    let mut turn = b - a;
    let whole = std::f32::consts::TAU;
    if sweep && turn < 0.0 {
        turn += whole;
    }
    if !sweep && turn > 0.0 {
        turn -= whole;
    }
    let n = (turn.abs() / 0.2).ceil().max(2.0) as usize;
    l.extend((1..=n).map(|k| if k == n { to } else { mid + egui::Vec2::angled(a + turn * k as f32 / n as f32) * r }));
}

// ---- shapes ----

/// A part of a circle's line, from the top, clockwise.
pub fn ring(p: &Painter, at: Pos2, r: f32, width: f32, share: f32, color: Color32) {
    let n = ((share * 64.0).ceil() as usize).max(1);
    let pts: Vec<Pos2> = (0..=n).map(|i| at + egui::Vec2::angled(-std::f32::consts::FRAC_PI_2 + std::f32::consts::TAU * share * i as f32 / n as f32) * r).collect();
    for q in [pts[0], pts[n]] {
        p.circle_filled(q, width / 2.0, color);
    }
    p.add(Shape::line(pts, Stroke::new(width, color)));
}

/// One tick: only on this computer. Two: safe in the channel.
pub fn ticks(p: &Painter, right: Pos2, two: bool, color: Color32) {
    let o = right + vec2(-16.0, -6.0);
    let s = Stroke::new(1.6, color);
    let path = |pts: &[(f32, f32)]| {
        let v: Vec<Pos2> = pts.iter().map(|q| o + vec2(q.0, q.1)).collect();
        for q in [v[0], v[v.len() - 1]] {
            p.circle_filled(q, 0.75, color);
        }
        p.add(Shape::line(v, s));
    };
    if two {
        path(&[(0.5, 6.5), (3.7, 10.0), (10.5, 2.0)]);
        path(&[(7.0, 10.0), (14.5, 2.0)]);
    } else {
        path(&[(4.5, 6.5), (7.7, 10.0), (14.5, 2.0)]);
    }
}

/// A picture that fills `r`, cut to fit, with rounded corners.
pub fn picture(p: &Painter, tex: &egui::TextureHandle, r: Rect, round: egui::CornerRadius) {
    let s = tex.resolution_vec2();
    let k = (r.width() / s.x).max(r.height() / s.y);
    let part = vec2(r.width() / k / s.x, r.height() / k / s.y);
    let uv = Rect::from_center_size(pos2(0.5, 0.5), part);
    p.add(egui::epaint::RectShape::filled(r, round, Color32::WHITE).with_texture(tex.id(), uv));
}

/// A round picture, a little lighter at the top.
pub fn ball(p: &Painter, at: Pos2, r: f32, color: Color32) {
    // Smooth at the edge, then the shades inside.
    p.circle_filled(at, r, color);
    let shade = |y: f32| mix(mix(color, Color32::WHITE, 0.20), mix(color, Color32::BLACK, 0.06), y);
    let mut m = Mesh::default();
    let n = 40;
    m.colored_vertex(at, shade(0.5));
    for k in 0..n {
        let v = egui::Vec2::angled(std::f32::consts::TAU * k as f32 / n as f32);
        m.colored_vertex(at + v * (r - 0.6), shade(v.y * 0.5 + 0.5));
        m.add_triangle(0, k + 1, (k + 1) % n + 1);
    }
    p.add(m);
}

/// From one colour to another, downwards.
pub fn fade(p: &Painter, r: Rect, top: Color32, bottom: Color32) {
    let mut m = Mesh::default();
    m.colored_vertex(r.left_top(), top);
    m.colored_vertex(r.right_top(), top);
    m.colored_vertex(r.right_bottom(), bottom);
    m.colored_vertex(r.left_bottom(), bottom);
    m.add_triangle(0, 1, 2);
    m.add_triangle(0, 2, 3);
    p.add(m);
}

#[cfg(test)]
mod tests {
    /// How far apart two colours are to the eye, from 1 to 21.
    fn contrast(a: super::Color32, b: super::Color32) -> f32 {
        let l = |c: super::Color32| {
            let f = |v: u8| {
                let v = v as f32 / 255.0;
                if v <= 0.03928 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
            };
            0.2126 * f(c.r()) + 0.7152 * f(c.g()) + 0.0722 * f(c.b()) + 0.05
        };
        let (a, b) = (l(a), l(b));
        a.max(b) / a.min(b)
    }

    #[test]
    fn words_can_be_read_in_every_theme() {
        let mut bad = vec![];
        for (theme, name) in crate::home::Theme::ALL {
            for accent in 0..=super::ACCENTS.len() as u8 {
                let t = super::colours(theme, accent);
                assert_eq!(t.dark, !theme.is_light());
                for (what, a, b, least) in [
                    ("ink", t.ink, t.bg, 9.0),
                    ("ink on a bubble", t.ink, t.bubble, 6.0),
                    ("small words", t.sub, t.bg, 4.5),
                    ("small words in settings", t.sub, t.page(), 4.4),
                    ("small words on a bubble", t.bubble_sub, t.bubble, 4.0),
                    ("links", t.link, t.bg, 4.4),
                    ("links on a bubble", t.bubble_link, t.bubble, 4.0),
                    ("a button", super::Th::ON, t.button, 3.8),
                    ("the chosen line", super::Color32::WHITE, t.sel, 3.8),
                    ("its small words", t.sel_ink, t.sel, 3.3),
                    ("the rail", t.rail_ink, t.rail, 4.5),
                    ("danger", t.danger, t.bg, 4.5),
                    ("warnings", t.warn, t.bg, 4.5),
                ] {
                    if contrast(a, b) < least {
                        bad.push(format!("{name} with accent {accent}: {what} has {:.2}, not {least}", contrast(a, b)));
                    }
                }
            }
        }
        assert!(bad.is_empty(), "{bad:#?}");
    }

    #[test]
    fn every_icon_stays_in_its_square() {
        for i in super::FOLDER_ICONS.iter().copied().chain([super::Ic::Search, super::Ic::Clip, super::Ic::Moon, super::Ic::Undo, super::Ic::Retry, super::Ic::Key, super::Ic::Lock, super::Ic::Unlock, super::Ic::Plane, super::Ic::Link, super::Ic::Eye, super::Ic::Sun, super::Ic::Info]) {
            for l in super::trace(i.path()) {
                assert!(l.iter().all(|p| (1.0..=23.0).contains(&p.x) && (1.0..=23.0).contains(&p.y)), "{i:?} {l:?}");
            }
        }
    }

    #[test]
    fn arabic_words_from_right_to_left() {
        assert_eq!(super::in_order("سيرة ذاتية.pdf"), "ذاتية سيرة.pdf");
        assert_eq!(super::in_order("صور العائلة 2024"), "2024 العائلة صور");
        assert!(!super::right_to_left("Résumé – final.pdf"));
    }
}
