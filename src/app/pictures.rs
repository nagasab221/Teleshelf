//! Preview pictures: fetched and unpacked off the window's thread, kept for a
//! while.

use crate::engine::Engine;
use crate::model::Id;
use eframe::egui::{self, ColorImage, TextureHandle, TextureOptions};
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::Instant;

enum Pic {
    Coming,
    Here(TextureHandle),
    /// There is none, or not yet. Worth asking again some time.
    No(Instant),
}

pub struct Pictures {
    all: HashMap<Id, (Pic, u64)>,
    tx: Sender<(Id, Option<ColorImage>)>,
    rx: Receiver<(Id, Option<ColorImage>)>,
    frame: u64,
    coming: usize,
}

const MOST: usize = 500;

impl Default for Pictures {
    fn default() -> Self {
        let (tx, rx) = channel();
        Pictures { all: HashMap::new(), tx, rx, frame: 0, coming: 0 }
    }
}

impl Pictures {
    /// Once a frame, before anything asks.
    pub fn frame(&mut self, ctx: &egui::Context) {
        self.frame += 1;
        while let Ok((sid, img)) = self.rx.try_recv() {
            self.coming -= 1;
            let pic = match img {
                Some(i) => Pic::Here(ctx.load_texture("preview", i, TextureOptions::LINEAR)),
                None => Pic::No(Instant::now()),
            };
            self.all.insert(sid, (pic, self.frame));
        }
        if self.all.len() > MOST {
            let mut ages: Vec<u64> = self.all.values().map(|p| p.1).collect();
            ages.sort_unstable();
            let old = ages[ages.len() - MOST * 3 / 4];
            let now = self.frame;
            self.all.retain(|_, p| p.1 >= old || p.1 + 2 > now || matches!(p.0, Pic::Coming));
        }
    }

    /// Textures belong to a window; a new one starts afresh.
    pub fn new_window(&mut self) {
        self.all.clear();
        self.coming = 0;
        (self.tx, self.rx) = channel();
    }

    pub fn get(&mut self, e: &Arc<Engine>, rt: &tokio::runtime::Handle, ctx: &egui::Context, id: Id, sid: Id) -> Option<TextureHandle> {
        let now = self.frame;
        if let Some((p, used)) = self.all.get_mut(&sid) {
            *used = now;
            match p {
                Pic::Here(t) => return Some(t.clone()),
                Pic::Coming => return None,
                Pic::No(at) if at.elapsed().as_secs() < 4 => return None,
                Pic::No(_) => {}
            }
        }
        if self.coming >= 10 {
            return None;
        }
        self.coming += 1;
        self.all.insert(sid, (Pic::Coming, now));
        let (e, tx, ctx) = (e.clone(), self.tx.clone(), ctx.clone());
        rt.spawn(async move {
            let img = match e.thumb(id).await {
                Some(b) => tokio::task::spawn_blocking(move || unpack(&b, 800)).await.ok().flatten(),
                None => None,
            };
            let _ = tx.send((sid, img));
            ctx.request_repaint();
        });
        None
    }
}

/// Unpacks a picture, no larger than `most` on its longer side.
pub fn unpack(b: &[u8], most: u32) -> Option<ColorImage> {
    use image::{DynamicImage, ImageDecoder, ImageReader};
    let mut r = ImageReader::new(std::io::Cursor::new(b)).with_guessed_format().ok()?;
    r.limits({
        let mut l = image::Limits::default();
        l.max_alloc = Some(1 << 30);
        l
    });
    let mut d = r.into_decoder().ok()?;
    let turn = d.orientation().ok();
    let mut i = DynamicImage::from_decoder(d).ok()?;
    if i.width().max(i.height()) > most {
        i = i.resize(most, most, image::imageops::FilterType::Triangle);
    }
    if let Some(t) = turn {
        i.apply_orientation(t);
    }
    let i = i.into_rgba8();
    Some(ColorImage::from_rgba_unmultiplied([i.width() as usize, i.height() as usize], i.as_raw()))
}
