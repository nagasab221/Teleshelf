//! The person's own picture, at the top of the menu and the settings. It's
//! kept on the shelf, sealed, so it's there wherever the shelf is opened.

use super::pictures::unpack;
use super::theme::*;
use super::widgets::*;
use super::{App, Msg};
use crate::engine::Engine;
use crate::model::Id;
use eframe::egui::{self, Align2, Color32, ColorImage, CornerRadius, Id as EId, Pos2, Rect, Sense, Stroke, TextureHandle, TextureOptions, Ui, Vec2, pos2, vec2};
use std::path::Path;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, channel};
use tokio::task::AbortHandle;

/// Larger files than this aren't even opened.
const HEAVIEST: u64 = 20_000_000;
/// Fewer pixels than this would only be a blur.
const LEAST: u32 = 160;
/// More than any camera makes, and too much to unpack.
const PIXELS: u64 = 64_000_000;
/// How large it's kept, and how large it is while it's being cut out.
const KEPT: u32 = 512;
const WORK: u32 = 1600;
/// The window it's cut out in.
const STAGE: f32 = 260.0;

#[derive(Default)]
pub struct Face {
    now: Option<Id>,
    tex: Option<TextureHandle>,
    coming: Option<Receiver<Option<ColorImage>>>,
    task: Option<AbortHandle>,
}

impl Drop for Face {
    fn drop(&mut self) {
        if let Some(t) = self.task.take() {
            t.abort();
        }
    }
}

impl Face {
    pub fn new_window(&mut self) {
        *self = Face::default();
    }

    /// Asks for it if need be. Done from the start and not only where it's
    /// shown, or it would come when the menu is open already.
    pub fn texture(&mut self, app: &App, e: &Arc<Engine>, ctx: &egui::Context) -> Option<&TextureHandle> {
        let want = e.face();
        if want != self.now {
            *self = Face::default();
            self.now = want;
            if let Some(id) = want {
                let (tx, rx) = channel();
                self.coming = Some(rx);
                let (e, ctx) = (Arc::downgrade(e), ctx.clone());
                let task = app.rt.spawn(async move {
                    let Some(b) = super::backdrop::fetch(e, id).await else { return };
                    let _ = tx.send(tokio::task::spawn_blocking(move || unpack(&b, KEPT)).await.ok().flatten());
                    ctx.request_repaint();
                });
                self.task = Some(task.abort_handle());
            }
        }
        if let Some(Ok(img)) = self.coming.as_ref().map(|c| c.try_recv()) {
            let o = TextureOptions { mipmap_mode: Some(egui::TextureFilter::Linear), ..TextureOptions::LINEAR };
            self.tex = img.map(|i| ctx.load_texture("face", i, o));
            self.coming = None;
        }
        self.tex.as_ref()
    }

    /// Draws it, and lets it be changed.
    pub fn draw(&mut self, app: &mut App, e: &Arc<Engine>, ui: &mut Ui, c: Pos2, size: f32) {
        let t = app.t;
        let r = Rect::from_center_size(c, Vec2::splat(size));
        let q = ui.interact(r, EId::unique(("face", size as i32)), Sense::click());
        named(&q, "Your picture");
        let there = e.face().is_some();
        match self.texture(app, e, ui.ctx()) {
            Some(x) => picture(ui.painter(), x, r, CornerRadius::same((size / 2.0) as u8)),
            None => {
                ball(ui.painter(), c, size / 2.0, t.button);
                let s = initials(&app.set.channel_title);
                if s.is_empty() {
                    icon(ui.painter(), Ic::Person, c, size * 0.5, Th::ON);
                } else {
                    text(ui.painter(), c, Align2::CENTER_CENTER, &s, size * 0.36, W::M, Th::ON, size);
                }
            }
        }
        let h = ui.ctx().animate_bool_with_time(q.id, q.hovered() || q.has_focus(), 0.1);
        if h > 0.0 {
            ui.painter().circle_filled(c, size / 2.0, Color32::from_black_alpha((130.0 * h) as u8));
            icon(ui.painter(), Ic::Pen, c, size * 0.4, Color32::WHITE.gamma_multiply(h));
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        if !there {
            if q.on_hover_text("Choose a picture").clicked() {
                choose(app);
            }
            return;
        }
        let (mut new, mut gone) = (false, false);
        egui::Popup::menu(&q).show(|ui| {
            new = item(ui, &t, Ic::Photo, "Choose another picture…");
            gone = item_c(ui, &t, Ic::Trash, "Remove the picture", t.danger);
        });
        if new {
            choose(app);
        }
        if gone {
            e.set_face(None);
        }
    }
}

/// The first letters of the first two words.
fn initials(name: &str) -> String {
    name.split_whitespace().filter_map(|w| w.chars().find(|c| c.is_alphanumeric())).take(2).flat_map(char::to_uppercase).collect()
}

fn choose(app: &App) {
    let post = app.post.clone();
    app.rt.spawn(async move {
        let f = if let Some(f) = super::prefs::chosen_for_a_test("TELESHELF_CHOOSE_PICTURE") {
            f
        } else {
            let d = rfd::AsyncFileDialog::new().set_title("Choose your picture").add_filter("Pictures", &["jpg", "jpeg", "png", "webp"]);
            let Some(f) = d.pick_file().await else { return };
            f.path().to_path_buf()
        };
        let r = tokio::task::spawn_blocking(move || look_at(&f)).await.unwrap_or_else(|_| Err(BROKEN.into()));
        post.send(Msg::Face(r));
    });
}

const BROKEN: &str = "That picture can't be read. It may be damaged.";

/// Opens a picture if it's fit to be someone's, or says why it isn't. What
/// can be told without unpacking it is looked at first.
fn look_at(f: &Path) -> Result<ColorImage, String> {
    let size = std::fs::metadata(f).map_err(|_| BROKEN)?.len();
    if size > HEAVIEST {
        return Err(format!("That file is too large, {}. It can have up to {}.", super::show::size(size), super::show::size(HEAVIEST)));
    }
    let b = std::fs::read(f).map_err(|_| BROKEN)?;
    let r = image::ImageReader::new(std::io::Cursor::new(&b)).with_guessed_format().map_err(|_| BROKEN)?;
    use image::ImageFormat as F;
    // What the file is, not what it's called.
    if !matches!(r.format(), Some(F::Jpeg | F::Png | F::WebP)) {
        return Err("Your picture has to be a JPEG, PNG or WebP file.".into());
    }
    let (w, h) = r.into_dimensions().map_err(|_| BROKEN)?;
    if w.min(h) < LEAST {
        return Err(format!("That picture is too small, {w} × {h}. It needs at least {LEAST} × {LEAST} pixels."));
    }
    if w as u64 * h as u64 > PIXELS {
        return Err(format!("That picture is too large, {w} × {h} pixels."));
    }
    if w.max(h) > 4 * w.min(h) {
        return Err("That picture is too long and narrow for this.".into());
    }
    let mut i = unpack(&b, WORK).ok_or(BROKEN)?;
    // Nothing shines through a face.
    i.pixels_mut().iter_mut().for_each(|p| *p = Color32::WHITE.blend(*p));
    let (mut low, mut high) = ([255u8; 3], [0u8; 3]);
    for p in i.pixels() {
        for (k, v) in [p.r(), p.g(), p.b()].into_iter().enumerate() {
            (low[k], high[k]) = (low[k].min(v), high[k].max(v));
        }
    }
    if (0..3).all(|k| high[k] - low[k] < 12) {
        return Err("There's nothing to see in that picture.".into());
    }
    Ok(i)
}

/// Choosing the part of a picture that's shown.
pub struct Crop {
    img: Arc<ColorImage>,
    tex: Option<TextureHandle>,
    /// The middle of the part, in pixels of the picture.
    mid: Vec2,
    /// From 0, all that fits, to 1.
    zoom: f32,
}

impl Crop {
    pub fn new(img: ColorImage) -> Crop {
        let mid = vec2(img.width() as f32, img.height() as f32) / 2.0;
        Crop { img: Arc::new(img), tex: None, mid, zoom: 0.0 }
    }

    /// The side of the part, in pixels of the picture.
    fn side(&self) -> f32 {
        let most = self.img.width().min(self.img.height()) as f32;
        let least = (most / 4.0).max(LEAST as f32).min(most);
        most * (least / most).powf(self.zoom)
    }

    /// Never beyond the edge.
    fn part(&mut self) -> Rect {
        let half = Vec2::splat(self.side() / 2.0);
        self.mid = self.mid.clamp(half, vec2(self.img.width() as f32, self.img.height() as f32) - half);
        Rect::from_center_size(self.mid.to_pos2(), half * 2.0)
    }

    /// The picture to move about, and a slider below it.
    pub fn draw(&mut self, ui: &mut Ui, t: &Th, top: Pos2) {
        let r = Rect::from_center_size(top + vec2(0.0, STAGE / 2.0), Vec2::splat(STAGE));
        let q = ui.interact(r, EId::unique("cut out"), Sense::click_and_drag());
        named(&q, "Move the picture");
        if q.dragged() {
            self.mid -= q.drag_delta() * self.side() / STAGE;
        }
        if q.hovered() {
            ui.ctx().set_cursor_icon(if q.dragged() { egui::CursorIcon::Grabbing } else { egui::CursorIcon::Grab });
            let by = ui.input(|i| i.smooth_scroll_delta().y / 400.0 + (i.zoom_delta() - 1.0));
            self.zoom = (self.zoom + by).clamp(0.0, 1.0);
        }
        let part = self.part();
        let size = vec2(self.img.width() as f32, self.img.height() as f32);
        let tex = self.tex.get_or_insert_with(|| ui.ctx().load_texture("cut out", self.img.clone(), TextureOptions::LINEAR));
        let uv = Rect::from_min_max((part.min.to_vec2() / size).to_pos2(), (part.max.to_vec2() / size).to_pos2());
        let p = ui.painter().with_clip_rect(r.intersect(ui.clip_rect()));
        p.image(tex.id(), r, uv, Color32::WHITE);
        // Dark around the circle, out to beyond the corners.
        let mut ring = egui::Mesh::default();
        const N: u32 = 128;
        for k in 0..=N {
            let way = Vec2::angled(k as f32 / N as f32 * std::f32::consts::TAU);
            ring.colored_vertex(r.center() + way * (STAGE / 2.0 - 1.0), Color32::from_black_alpha(150));
            ring.colored_vertex(r.center() + way * STAGE * 0.75, Color32::from_black_alpha(150));
            if k > 0 {
                let i = 2 * k;
                ring.add_triangle(i - 2, i - 1, i);
                ring.add_triangle(i - 1, i, i + 1);
            }
        }
        p.add(ring);
        p.circle_stroke(r.center(), STAGE / 2.0 - 1.0, Stroke::new(1.5, Color32::from_white_alpha(170)));
        let s = Rect::from_center_size(pos2(r.center().x, r.bottom() + 22.0), vec2(STAGE - 72.0, 30.0));
        icon(ui.painter(), Ic::Photo, pos2(r.left() + 12.0, s.center().y), 14.0, t.sub);
        icon(ui.painter(), Ic::Photo, pos2(r.right() - 12.0, s.center().y), 21.0, t.sub);
        slide(ui, t, s, "Size", &mut self.zoom);
    }

    /// Cuts it out and keeps it.
    pub fn keep(&mut self, app: &App, e: &Arc<Engine>) {
        let (part, img, e, post) = (self.part(), self.img.clone(), e.clone(), app.post.clone());
        app.rt.spawn_blocking(move || {
            if cut(&img, part).and_then(|b| e.set_face(Some(&b))).is_none() {
                post.send(Msg::Say("The picture couldn't be kept: is the disk full?".into()));
            }
        });
    }
}

fn cut(i: &ColorImage, part: Rect) -> Option<Vec<u8>> {
    let whole = image::RgbImage::from_raw(i.width() as u32, i.height() as u32, i.pixels().iter().flat_map(|p| [p.r(), p.g(), p.b()]).collect())?;
    let side = (part.width().round() as u32).clamp(1, whole.width().min(whole.height()));
    let (x, y) = ((part.min.x.max(0.0) as u32).min(whole.width() - side), (part.min.y.max(0.0) as u32).min(whole.height() - side));
    let mut o = image::imageops::crop_imm(&whole, x, y, side, side).to_image();
    if side > KEPT {
        o = image::imageops::resize(&o, KEPT, KEPT, image::imageops::FilterType::CatmullRom);
    }
    let mut out = vec![];
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 88).encode_image(&o).ok()?;
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(dir: &Path, name: &str, w: u32, h: u32, f: impl Fn(u32, u32) -> [u8; 4]) -> std::path::PathBuf {
        let p = dir.join(name);
        image::RgbaImage::from_fn(w, h, |x, y| image::Rgba(f(x, y))).save_with_format(&p, image::ImageFormat::from_path(&p).unwrap()).unwrap();
        p
    }

    #[test]
    fn only_pictures_that_make_sense_are_taken() {
        let d = crate::test_dir();
        let d = d.path();
        let many = |x: u32, y: u32| [x as u8, y as u8, (x ^ y) as u8, 255];
        assert!(look_at(&file(d, "good.png", 400, 300, many)).is_ok());
        let no = |p: &Path, why: &str| {
            let r = look_at(p).err().unwrap_or_else(|| panic!("{} was taken", p.display()));
            assert!(r.contains(why), "{r}");
        };
        no(&file(d, "small.png", 100, 400, many), "too small");
        no(&file(d, "long.png", 1000, 200, many), "long and narrow");
        no(&file(d, "blank.png", 300, 300, |_, _| [9, 9, 9, 255]), "nothing to see");
        no(&file(d, "clear.png", 300, 300, |x, _| [x as u8, 0, 0, 0]), "nothing to see");
        no(&file(d, "other.bmp", 300, 300, many), "JPEG, PNG or WebP");
        std::fs::write(d.join("words.jpg"), "not a picture").unwrap();
        no(&d.join("words.jpg"), "JPEG, PNG or WebP");
        // Breaks off in the middle.
        let b = std::fs::read(d.join("good.png")).unwrap();
        std::fs::write(d.join("half.png"), &b[..b.len() / 2]).unwrap();
        no(&d.join("half.png"), "can't be read");
        std::fs::File::create(d.join("heavy.png")).unwrap().set_len(HEAVIEST + 1).unwrap();
        no(&d.join("heavy.png"), "too large");
        // Claims to be huge in a few bytes.
        let mut b = std::fs::read(d.join("good.png")).unwrap();
        b[16..24].copy_from_slice(&[0, 0, 0x75, 0x30, 0, 0, 0x75, 0x30]);
        std::fs::write(d.join("bomb.png"), &b).unwrap();
        assert!(look_at(&d.join("bomb.png")).is_err());
    }

    #[test]
    fn the_part_that_was_chosen_is_cut_out() {
        // Left half dark, right half light.
        let i = ColorImage::new([900, 300], (0..900 * 300).map(|n| if n % 900 < 450 { Color32::BLACK } else { Color32::WHITE }).collect());
        let mut c = Crop::new(i);
        c.mid = vec2(5000.0, -7.0);
        let r = c.part();
        assert_eq!(r, Rect::from_min_size(pos2(600.0, 0.0), vec2(300.0, 300.0)));
        let o = image::load_from_memory(&cut(&c.img, r).unwrap()).unwrap().into_rgb8();
        assert_eq!(o.dimensions(), (300, 300));
        assert!(o.pixels().all(|p| p.0[0] > 240));
        c.zoom = 1.0;
        assert_eq!(c.part().width(), LEAST as f32);
        assert_eq!((initials("My shelf"), initials(" رف الصور"), initials("- 7 days")), ("MS".into(), "را".into(), "7D".into()));
    }
}
