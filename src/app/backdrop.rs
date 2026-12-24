//! What's behind the files: little drawings, one colour, or a picture.

use super::App;
use super::pictures::unpack;
use super::theme::*;
use crate::engine::Engine;
use crate::home::{Back, Look};
use crate::model::Id;
use eframe::egui::{self, Color32, ColorImage, Rect, TextureHandle, TextureOptions, Ui};
use std::sync::{Arc, Weak};
use std::sync::mpsc::{Receiver, channel};
use std::time::Duration;
use tokio::task::AbortHandle;

/// No screen shows more of it, and it stays a small file.
const MOST: u32 = 2560;

#[derive(Default)]
pub struct Backdrop {
    /// Which picture, and whether blurred.
    now: Option<(Id, bool)>,
    tex: Option<TextureHandle>,
    coming: Option<Receiver<Option<ColorImage>>>,
    task: Option<AbortHandle>,
}

impl Drop for Backdrop {
    fn drop(&mut self) {
        if let Some(t) = self.task.take() {
            t.abort();
        }
    }
}

impl Backdrop {
    /// Asks for the picture if need be.
    pub fn texture(&mut self, app: &App, e: &Arc<Engine>, ctx: &egui::Context) -> Option<&TextureHandle> {
        let want = e.background().map(|id| (id, app.set.back_blur));
        if want != self.now {
            self.now = want;
            self.coming = None;
            if let Some(t) = self.task.take() {
                t.abort();
            }
            if want.is_none() {
                self.tex = None;
            }
            if let Some((id, blur)) = want {
                let (tx, rx) = channel();
                self.coming = Some(rx);
                // Not holding on to the shelf while it waits.
                let (e, ctx) = (Arc::downgrade(e), ctx.clone());
                let task = app.rt.spawn(async move {
                    let Some(b) = fetch(e, id).await else { return };
                    let img = tokio::task::spawn_blocking(move || if blur { soften(&b) } else { unpack(&b, MOST) }).await.ok().flatten();
                    let _ = tx.send(img);
                    ctx.request_repaint();
                });
                self.task = Some(task.abort_handle());
            }
        }
        if let Some(Ok(img)) = self.coming.as_ref().map(|c| c.try_recv()) {
            self.tex = img.map(|i| ctx.load_texture("background", i, TextureOptions::LINEAR));
            self.coming = None;
        }
        self.tex.as_ref()
    }

    pub fn new_window(&mut self) {
        *self = Backdrop::default();
    }

    pub fn draw(&mut self, app: &App, e: &Arc<Engine>, ui: &Ui, r: Rect) {
        let t = app.t;
        let p = ui.painter();
        match app.set.back {
            Back::Picture => {
                if let Some(tex) = self.texture(app, e, ui.ctx()) {
                    picture(p, tex, r, 0.0.into());
                    p.rect_filled(r, 0.0, (if t.dark { Color32::BLACK } else { Color32::WHITE }).gamma_multiply(app.set.back_dim as f32 / 100.0));
                    return;
                }
                paper(ui, r, &t);
            }
            Back::Pattern if app.set.look == Look::Chat => paper(ui, r, &t),
            Back::Plain if app.set.look == Look::Chat => {
                p.rect_filled(r, 0.0, t.chat);
            }
            _ => {
                p.rect_filled(r, 0.0, t.page());
            }
        }
    }
}

impl App {
    /// A ground for lists: lets a picture behind it shine through a little.
    pub fn ground(&self, c: Color32) -> Color32 {
        if self.set.back == Back::Picture { c.gamma_multiply(if self.t.dark { 0.80 } else { 0.86 }) } else { c }
    }
}

/// All of a picture, however long that takes. Doesn't keep the shelf open.
pub async fn fetch(e: Weak<Engine>, id: Id) -> Option<Vec<u8>> {
    let size = e.upgrade()?.size(id);
    let mut b = Vec::with_capacity(size as usize);
    while (b.len() as u64) < size {
        let e = e.upgrade()?;
        let r = e.read(id, b.len() as u64, 4 << 20, Duration::from_secs(60)).await;
        drop(e);
        match r {
            Ok(p) if !p.is_empty() => b.extend(p),
            _ => tokio::time::sleep(Duration::from_secs(5)).await,
        }
    }
    Some(b)
}

/// Blurred so much that a small one will do.
fn soften(b: &[u8]) -> Option<ColorImage> {
    let i = unpack(b, 480)?;
    let i = image::RgbaImage::from_raw(i.width() as u32, i.height() as u32, i.pixels().iter().flat_map(|p| p.to_array()).collect())?;
    let i = image::imageops::fast_blur(&i, 9.0);
    Some(ColorImage::from_rgba_unmultiplied([i.width() as usize, i.height() as usize], i.as_raw()))
}

/// Makes a picture of the person's ready to be kept as the background.
pub fn prepare(b: &[u8]) -> Option<Vec<u8>> {
    let i = unpack(b, MOST).or_else(|| super::viewer::other(b, MOST))?;
    let i = image::RgbaImage::from_raw(i.width() as u32, i.height() as u32, i.pixels().iter().flat_map(|p| p.to_array()).collect())?;
    let mut out = vec![];
    let i = image::DynamicImage::ImageRgba8(i).into_rgb8();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 88).encode_image(&i).ok()?;
    Some(out)
}
