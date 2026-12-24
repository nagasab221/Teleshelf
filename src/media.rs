//! Small preview pictures, and how long and how large things are.

use crate::model::Facts;
use crate::os::{patient, quiet};
use std::io::Cursor;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum Kind {
    Picture,
    Video,
    Sound,
    Document,
    Archive,
    Code,
    Other,
}

pub fn kind(name: &str) -> Kind {
    let end = name.rsplit_once('.').map_or("", |n| n.1).to_ascii_lowercase();
    match end.as_str() {
        "jpg" | "jpeg" | "png" | "webp" | "gif" | "bmp" | "tif" | "tiff" | "heic" | "heif" | "avif" | "jxl" | "svg" | "dng" | "cr2" | "cr3" | "nef" | "arw" | "raf" | "orf" | "rw2" | "psd" | "xcf" | "kra" => Kind::Picture,
        "mp4" | "mkv" | "mov" | "webm" | "avi" | "m4v" | "ts" | "mts" | "m2ts" | "wmv" | "flv" | "mpg" | "mpeg" | "3gp" | "ogv" | "mxf" | "braw" | "r3d" => Kind::Video,
        "mp3" | "flac" | "m4a" | "ogg" | "opus" | "wav" | "aac" | "wma" | "aiff" | "aif" | "alac" | "mka" => Kind::Sound,
        "pdf" | "doc" | "docx" | "odt" | "rtf" | "txt" | "md" | "xls" | "xlsx" | "ods" | "csv" | "ppt" | "pptx" | "odp" | "epub" | "mobi" | "azw3" | "djvu" | "srt" | "ass" | "vtt" | "tex" | "log" => Kind::Document,
        "zip" | "rar" | "7z" | "tar" | "gz" | "xz" | "zst" | "bz2" | "tgz" | "iso" | "img" | "apk" | "exe" | "msi" | "deb" | "rpm" | "dmg" | "appimage" | "jar" | "cab" => Kind::Archive,
        "rs" | "py" | "js" | "html" | "css" | "c" | "h" | "cpp" | "java" | "kt" | "go" | "sh" | "json" | "toml" | "yaml" | "yml" | "xml" | "sql" | "lua" => Kind::Code,
        _ => Kind::Other,
    }
}

/// The longer side of a preview, in pixels.
pub const SIDE: u32 = 400;
/// Pages are read, not only looked at.
const PAGE: u32 = 560;
/// The most a preview may take up in the channel.
const MOST: usize = 96 * 1024;

fn jpeg(img: image::DynamicImage) -> Option<Vec<u8>> {
    // What's see-through becomes a middle grey, good on light and dark.
    let img = if img.color().has_alpha() {
        let mut under = image::RgbaImage::from_pixel(img.width(), img.height(), image::Rgba([128, 130, 134, 255]));
        image::imageops::overlay(&mut under, &img.to_rgba8(), 0, 0);
        image::DynamicImage::ImageRgba8(under)
    } else {
        img
    };
    let rgb = img.to_rgb8();
    for quality in [78, 60, 40] {
        let mut out = vec![];
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, quality).encode_image(&rgb).ok()?;
        if out.len() <= MOST {
            return Some(out);
        }
    }
    None
}

fn picture(path: &Path) -> Option<(Vec<u8>, Facts)> {
    use image::ImageDecoder;
    let mut r = image::ImageReader::open(path).ok()?.with_guessed_format().ok()?;
    let mut limits = image::Limits::default();
    limits.max_alloc = Some(1 << 30);
    r.limits(limits);
    let mut d = r.into_decoder().ok()?;
    let turn = d.orientation().ok();
    let mut img = image::DynamicImage::from_decoder(d).ok()?;
    if let Some(t) = turn {
        img.apply_orientation(t);
    }
    let facts = Facts { width: img.width(), height: img.height(), length: 0 };
    let small = if img.width().max(img.height()) > SIDE { img.thumbnail(SIDE, SIDE) } else { img };
    Some((jpeg(small)?, facts))
}

/// Runs a program for at most `limit`, returning what it prints.
fn run(mut c: Command, limit: Duration) -> Option<Vec<u8>> {
    use std::io::Read;
    let mut child = c.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().ok()?;
    let mut out = child.stdout.take()?;
    let reader = std::thread::spawn(move || {
        let mut b = vec![];
        out.by_ref().take(64 << 20).read_to_end(&mut b).ok().map(|_| b)
    });
    let began = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(s)) => {
                let b = reader.join().ok()??;
                return s.success().then_some(b);
            }
            Ok(None) if began.elapsed() < limit => std::thread::sleep(Duration::from_millis(15)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
}

fn probe(path: &Path) -> Option<Facts> {
    let mut c = quiet("ffprobe");
    c.args(["-v", "error", "-show_entries", "stream=codec_type,width,height:stream_side_data=rotation:format=duration", "-of", "json"]).arg(path);
    let v: serde_json::Value = serde_json::from_slice(&run(c, Duration::from_secs(20))?).ok()?;
    let mut f = Facts::default();
    if let Some(s) = v["streams"].as_array()?.iter().find(|s| s["codec_type"] == "video" && s["width"].as_u64() > Some(0)) {
        (f.width, f.height) = (s["width"].as_u64()? as u32, s["height"].as_u64().unwrap_or(0) as u32);
        let turned = s["side_data_list"].as_array().into_iter().flatten().find_map(|d| d["rotation"].as_i64()).unwrap_or(0);
        if turned % 180 != 0 {
            (f.width, f.height) = (f.height, f.width);
        }
    }
    f.length = v["format"]["duration"].as_str().and_then(|d| d.parse::<f64>().ok()).map_or(0, |d| (d * 1000.0).clamp(0.0, u32::MAX as f64) as u32);
    Some(f)
}

fn frame(path: &Path, at: f64) -> Option<image::DynamicImage> {
    let mut c = quiet("ffmpeg");
    c.args(["-v", "error", "-nostdin", "-ss", &format!("{at:.2}"), "-i"]).arg(path);
    c.args(["-map", "0:v:0", "-frames:v", "1", "-vf", &format!("scale='if(gt(iw,ih),min({SIDE},iw),-2)':'if(gt(iw,ih),-2,min({SIDE},ih))'"), "-f", "image2pipe", "-c:v", "png", "-"]);
    let b = run(c, Duration::from_secs(40))?;
    image::load(Cursor::new(b), image::ImageFormat::Png).ok()
}

/// The first page of a PDF. The file may be called anything.
fn page(path: &Path) -> Option<image::DynamicImage> {
    let mut c = quiet("pdftoppm");
    c.args(["-q", "-f", "1", "-l", "1", "-singlefile", "-scale-to", &PAGE.to_string(), "-png"]).arg(path);
    image::load(Cursor::new(run(c, Duration::from_secs(20))?), image::ImageFormat::Png).ok()
}

/// Whether the file has pages that can be shown.
pub fn has_pages(name: &str) -> bool {
    name.len() > 4 && name.to_ascii_lowercase().ends_with(".pdf")
}

/// Makes a version of a video that plays while it loads on a slow line: 720
/// lines, 30 pictures a second, about 2 Mbit/s. False if it can't be done.
/// Stops when it's dropped.
pub async fn small(from: &Path, to: &Path) -> bool {
    let mut c = tokio::process::Command::from(patient("ffmpeg"));
    c.args(["-v", "error", "-nostdin", "-y", "-hwaccel", "auto", "-i"]).arg(from);
    c.args(["-map", "0:v:0", "-map", "0:a:0?", "-sn", "-dn", "-map_metadata", "-1"]);
    c.args(["-vf", "fps=30,scale='if(gt(iw,ih),-2,min(720,iw))':'if(gt(iw,ih),min(720,ih),-2)',format=yuv420p"]);
    c.args(["-c:v", "libx264", "-preset", "veryfast", "-threads", "4", "-crf", "25", "-maxrate", "2M", "-bufsize", "4M", "-g", "60"]);
    c.args(["-c:a", "aac", "-b:a", "96k", "-ac", "2", "-movflags", "+faststart", "-f", "mp4"]).arg(to);
    c.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).kill_on_drop(true);
    let Ok(mut child) = c.spawn() else { return false };
    matches!(tokio::time::timeout(Duration::from_secs(3 * 3600), child.wait()).await, Ok(Ok(s)) if s.success())
}

/// A preview, if there can be one, and what else can be told. `name` says what
/// kind of file it is, as the file itself may be called something else.
pub fn look(path: &Path, name: &str) -> (Option<Vec<u8>>, Facts) {
    match kind(name) {
        Kind::Picture => {
            if let Some((b, f)) = picture(path) {
                return (Some(b), f);
            }
            if name.to_ascii_lowercase().ends_with(".svg") {
                return (None, Facts::default());
            }
            let mut f = probe(path).unwrap_or_default();
            f.length = 0;
            (frame(path, 0.0).and_then(jpeg), f)
        }
        Kind::Video => {
            let Some(f) = probe(path) else { return (None, Facts::default()) };
            if f.width == 0 {
                return (None, f);
            }
            // Past black openings, but not far into short ones.
            let at = (f.length as f64 / 1000.0 * 0.1).min(30.0);
            (frame(path, at).or_else(|| frame(path, 0.0)).and_then(jpeg), f)
        }
        Kind::Sound => {
            let mut f = probe(path).unwrap_or_default();
            // Its cover, if it has one.
            let cover = if f.width > 0 { frame(path, 0.0).and_then(jpeg) } else { None };
            (f.width, f.height) = (0, 0);
            (cover, f)
        }
        Kind::Document if has_pages(name) => (page(path).and_then(jpeg), Facts::default()),
        _ => (None, Facts::default()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn previews_are_small_and_facts_right() {
        let d = crate::test_dir();
        let p = d.path().join("cached-under-an-odd-name");
        image::RgbImage::from_fn(1200, 800, |x, y| image::Rgb([x as u8, y as u8, (x * y) as u8])).save_with_format(&p, image::ImageFormat::Png).unwrap();
        let (b, f) = look(&p, "photo.png");
        let img = image::load_from_memory(&b.unwrap()).unwrap();
        assert_eq!((img.width(), f.width, f.height), (SIDE, 1200, 800));
        assert_eq!(look(&p, "text.txt"), (None, Facts::default()));
        std::fs::write(&p, b"not a picture").unwrap();
        assert!(look(&p, "broken.jpg").0.is_none());

        // The smallest there is: one empty page, twice as high as wide.
        let pdf = d.path().join("no-ending");
        std::fs::write(&pdf, "%PDF-1.4\n1 0 obj<</Type/Catalog/Pages 2 0 R>>endobj\n2 0 obj<</Type/Pages/Kids[3 0 R]/Count 1>>endobj\n3 0 obj<</Type/Page/Parent 2 0 R/MediaBox[0 0 100 200]>>endobj\ntrailer<</Root 1 0 R>>\n").unwrap();
        if Command::new("pdftoppm").arg("-v").output().is_ok() {
            let img = image::load_from_memory(&look(&pdf, "Notes.PDF").0.unwrap()).unwrap();
            assert_eq!((img.width(), img.height()), (PAGE / 2, PAGE));
            assert!(look(&p, "broken.pdf").0.is_none());
        }

        let v = d.path().join("v.mp4");
        let made = Command::new("ffmpeg").args(["-v", "error", "-f", "lavfi", "-i", "testsrc=s=640x360:d=3", "-pix_fmt", "yuv420p"]).arg(&v).status();
        if made.is_ok_and(|s| s.success()) {
            let (b, f) = look(&v, "v.mp4");
            assert!(b.is_some());
            assert_eq!((f.width, f.height, f.length), (640, 360, 3000));
        }
    }
}
