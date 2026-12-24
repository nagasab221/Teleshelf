//! Files and pictures on the clipboard. egui's own knows text and plain
//! pictures only; file managers want lists of files.

#[cfg(unix)]
use std::path::Path;
use std::path::PathBuf;

pub enum Got {
    Files(Vec<PathBuf>),
    /// A picture, and what kind of file it is.
    Picture(Vec<u8>, &'static str),
    Nothing,
}

#[cfg(unix)]
const FILES: &str = "text/uri-list";
#[cfg(unix)]
/// GNOME's and Xfce's file managers ask for this one.
const GNOME: &str = "x-special/gnome-copied-files";
#[cfg(unix)]
const PICTURES: [(&str, &str); 3] = [("image/png", "png"), ("image/jpeg", "jpg"), ("image/webp", "webp")];

/// The address of a file.
#[cfg(unix)]
pub fn address(p: &Path) -> String {
    use std::os::unix::ffi::OsStrExt;
    let mut s = String::from("file://");
    for b in p.as_os_str().as_bytes() {
        match b {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'/' | b'-' | b'_' | b'.' | b'~' => s.push(*b as char),
            _ => s += &format!("%{b:02X}"),
        }
    }
    s
}

/// Puts files there, and what's in the picture if it's one: whoever pastes
/// takes what suits them. Waits for other programs: not for the window's
/// thread.
#[cfg(windows)]
pub fn put(files: &[PathBuf], picture: Option<Vec<u8>>) -> Result<(), String> {
    let bad = |e: &dyn std::fmt::Display| format!("It couldn't be copied: {e}");
    let list: Vec<String> = files.iter().map(|p| p.to_string_lossy().replace('/', "\\")).collect();
    if let Some(p) = &picture {
        let i = image::load_from_memory(p).map_err(|e| bad(&e))?.into_rgba8();
        let c = &mut OTHER.lock();
        other(c)?.set_image(arboard::ImageData { width: i.width() as usize, height: i.height() as usize, bytes: i.into_raw().into() }).map_err(|e| bad(&e))?;
    }
    if list.is_empty() {
        return Ok(());
    }
    // Others look at it as soon as something's there.
    let mut c = clipboard_win::Clipboard::new_attempts(10);
    for _ in 0..40 {
        if c.is_ok() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
        c = clipboard_win::Clipboard::new_attempts(10);
    }
    let _open = c.map_err(|e| bad(&e))?;
    if picture.is_none() {
        clipboard_win::raw::empty().map_err(|e| bad(&e))?;
    }
    clipboard_win::raw::set_file_list_with(&list, clipboard_win::options::NoClear).map_err(|e| bad(&e))
}

/// Puts files there, and what's in the picture if it's one, as PNG. It waits
/// for the desktop: not for the window's thread.
#[cfg(unix)]
pub fn put(files: &[PathBuf], picture: Option<Vec<u8>>) -> Result<(), String> {
    use wl_clipboard_rs::copy::{MimeSource, MimeType, Options, Source};
    let list: Vec<String> = files.iter().map(|p| address(p)).collect();
    let mut all: Vec<(&str, Vec<u8>)> = vec![];
    if let Some(p) = &picture {
        all.push(("image/png", p.clone()));
    }
    if !list.is_empty() {
        all.push((FILES, (list.join("\r\n") + "\r\n").into_bytes()));
        all.push((GNOME, format!("copy\n{}", list.join("\n")).into_bytes()));
    }
    let all = all.into_iter().map(|(m, b)| MimeSource { source: Source::Bytes(b.into()), mime_type: MimeType::Specific(m.into()) }).collect();
    let mut o = Options::new();
    o.omit_additional_text_mime_types(true);
    if std::env::var_os("WAYLAND_DISPLAY").is_some() && o.copy_multi(all).is_ok() {
        return Ok(());
    }
    // X11, or a desktop that only allows it with the window's help.
    let mut kept = OTHER.lock();
    let c = other(&mut kept)?;
    match picture.as_deref().and_then(|p| image::load_from_memory(p).ok()) {
        Some(i) => {
            let i = i.into_rgba8();
            c.set_image(arboard::ImageData { width: i.width() as usize, height: i.height() as usize, bytes: i.into_raw().into() })
        }
        None => c.set().file_list(files),
    }
    .map_err(|e| format!("It couldn't be copied: {e}"))
}

/// It has to stay, or what was copied goes with it.
static OTHER: parking_lot::Mutex<Option<arboard::Clipboard>> = parking_lot::Mutex::new(None);

fn other(kept: &mut Option<arboard::Clipboard>) -> Result<&mut arboard::Clipboard, String> {
    if kept.is_none() {
        *kept = Some(arboard::Clipboard::new().map_err(|e| format!("The clipboard can't be reached: {e}"))?);
    }
    Ok(kept.as_mut().expect("just made"))
}

/// What's there. Waits for the program it's from.
pub fn get() -> Got {
    #[cfg(unix)]
    if std::env::var_os("WAYLAND_DISPLAY").is_some()
        && let Some(g) = get_wayland()
    {
        return g;
    }
    let mut kept = OTHER.lock();
    let Ok(c) = other(&mut kept) else { return Got::Nothing };
    if let Ok(l) = c.get().file_list()
        && !l.is_empty()
    {
        return Got::Files(l);
    }
    let Some(i) = c.get_image().ok().and_then(|i| image::RgbaImage::from_raw(i.width as u32, i.height as u32, i.bytes.into_owned())) else { return Got::Nothing };
    png(&i.into()).map_or(Got::Nothing, |b| Got::Picture(b, "png"))
}

/// `None` where this way isn't there.
#[cfg(unix)]
fn get_wayland() -> Option<Got> {
    use std::io::Read;
    use wl_clipboard_rs::paste::{ClipboardType, Error, MimeType, Seat, get_contents, get_mime_types};
    let kinds = match get_mime_types(ClipboardType::Regular, Seat::Unspecified) {
        Ok(k) => k,
        Err(Error::ClipboardEmpty | Error::NoMimeType | Error::NoSeats) => return Some(Got::Nothing),
        Err(_) => return None,
    };
    let read = |m: &str| {
        let (pipe, _) = get_contents(ClipboardType::Regular, Seat::Unspecified, MimeType::Specific(m)).ok()?;
        let mut b = vec![];
        // Nobody copies a picture this large; it may be something that never ends.
        pipe.take(300 << 20).read_to_end(&mut b).ok()?;
        (!b.is_empty()).then_some(b)
    };
    if kinds.contains(FILES)
        && let Some(b) = read(FILES)
    {
        let l = super::dnd::files(&String::from_utf8_lossy(&b));
        if !l.is_empty() {
            return Some(Got::Files(l));
        }
    }
    for (m, end) in PICTURES {
        if kinds.contains(m)
            && let Some(b) = read(m)
        {
            return Some(Got::Picture(b, end));
        }
    }
    Some(Got::Nothing)
}

/// A picture as PNG, quickly rather than small.
pub fn png(i: &image::DynamicImage) -> Option<Vec<u8>> {
    use image::codecs::png::{CompressionType, FilterType, PngEncoder};
    let mut b = vec![];
    i.write_with_encoder(PngEncoder::new_with_quality(&mut b, CompressionType::Fast, FilterType::Sub)).ok()?;
    Some(b)
}

/// The bytes of a picture file as PNG, the right way up.
pub fn as_png(b: Vec<u8>) -> Option<Vec<u8>> {
    if b.starts_with(b"\x89PNG") {
        return Some(b);
    }
    let i = super::pictures::unpack(&b, u32::MAX).or_else(|| super::viewer::other(&b, u32::MAX))?;
    let [w, h] = i.resolution();
    let raw: Vec<u8> = i.pixels().iter().flat_map(|c| c.to_srgba_unmultiplied()).collect();
    png(&image::RgbaImage::from_raw(w as u32, h as u32, raw)?.into())
}

#[cfg(test)]
mod tests {
    #[cfg(unix)]
    #[test]
    fn addresses_there_and_back() {
        let p = std::path::PathBuf::from("/a b/100% ع#?.jpg");
        assert_eq!(super::super::dnd::files(&super::address(&p)), [p]);
    }

    #[test]
    fn pictures_become_png() {
        let mut b = std::io::Cursor::new(vec![]);
        image::RgbImage::from_pixel(40, 20, image::Rgb([200, 30, 30])).write_to(&mut b, image::ImageFormat::Jpeg).unwrap();
        let p = image::load_from_memory(&super::as_png(b.into_inner()).unwrap()).unwrap();
        assert_eq!((p.width(), p.height()), (40, 20));
    }
}
