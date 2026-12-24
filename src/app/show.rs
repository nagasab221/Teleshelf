//! Turning numbers into words.

use super::theme::{COLOURS, Ic};
use crate::media::Kind;
use crate::model::Item;
use eframe::egui::Color32;

pub fn size(n: u64) -> String {
    let mut v = n as f64;
    for u in ["bytes", "KB", "MB", "GB"] {
        if v < 999.5 {
            return match u {
                "bytes" if n == 1 => "1 byte".into(),
                "bytes" | "KB" => format!("{v:.0} {u}"),
                _ if v < 99.95 => format!("{v:.1} {u}"),
                _ => format!("{v:.0} {u}"),
            };
        }
        v /= 1000.0;
    }
    format!("{v:.2} TB")
}

/// "2.1 of 3.4 GB"
pub fn part_of(done: u64, all: u64) -> String {
    let (a, b) = (size(done), size(all));
    match (a.split_once(' '), b.split_once(' ')) {
        (Some((n, u)), Some((_, v))) if u == v => format!("{n} of {b}"),
        _ => format!("{a} of {b}"),
    }
}

/// 12345 as 12,345.
pub fn number(n: usize) -> String {
    let s = n.to_string();
    s.bytes().enumerate().flat_map(|(i, b)| (i > 0 && (s.len() - i) % 3 == 0).then_some(',').into_iter().chain([b as char])).collect()
}

/// Only the first two digits of a speed: the others never stand still.
pub fn about(n: f64) -> u64 {
    if n < 100.0 {
        return n as u64;
    }
    let k = 10f64.powi(n.log10() as i32 - 1);
    ((n / k).round() * k) as u64
}

pub fn count(n: usize, one: &str, many: &str) -> String {
    format!("{} {}", grouped(n), if n == 1 { one } else { many })
}

fn grouped(n: usize) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// Seconds as "1:32:10".
pub fn length(s: u32) -> String {
    if s >= 3600 { format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60) } else { format!("{}:{:02}", s / 60, s % 60) }
}

/// How much is done. Never 100% too early, and a decimal where a whole
/// percent takes long.
pub fn percent(done: u64, all: u64) -> String {
    if all == 0 || done >= all {
        return "100%".into();
    }
    let k = (done as u128 * 1000 / all as u128) as u64;
    if all >= 1_000_000_000 { format!("{}.{}%", k / 10, k % 10) } else { format!("{}%", k / 10) }
}

/// "about 3 hours"
pub fn wait(s: u64) -> String {
    match s {
        0..=50 => "less than a minute".into(),
        51..=5400 => count((s as usize).div_ceil(60), "minute", "minutes"),
        5401..=129_600 => format!("{} hours", (s + 1800) / 3600),
        _ => format!("{} days", (s + 43_200) / 86_400),
    }
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Day {
    pub year: i32,
    pub month: u8,
    pub day: u8,
    pub week: u8,
    pub hour: u8,
    pub minute: u8,
}

const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
const LONG: [&str; 12] = ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"];
const WEEK: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];

/// Milliseconds since 1970, on the local clock.
pub fn local(ms: i64) -> Day {
    let secs: libc::time_t = ms.div_euclid(1000);
    // SAFETY: a plain struct, filled by the call.
    let mut t: libc::tm = unsafe { std::mem::zeroed() };
    unsafe { libc::localtime_r(&secs, &mut t) };
    Day { year: t.tm_year + 1900, month: t.tm_mon as u8, day: t.tm_mday as u8, week: t.tm_wday as u8, hour: t.tm_hour as u8, minute: t.tm_min as u8 }
}

impl Day {
    pub fn date(&self) -> (i32, u8, u8) {
        (self.year, self.month, self.day)
    }
    pub fn clock(&self) -> String {
        format!("{:02}:{:02}", self.hour, self.minute)
    }
}

/// The day, as a heading.
pub fn day(ms: i64, now: i64) -> String {
    let (d, n) = (local(ms), local(now));
    if d.date() == n.date() {
        "Today".into()
    } else if d.date() == local(now - 86_400_000).date() {
        "Yesterday".into()
    } else if d.year == n.year {
        format!("{} {}", d.day, LONG[d.month as usize])
    } else {
        format!("{} {} {}", d.day, LONG[d.month as usize], d.year)
    }
}

pub fn month(ms: i64) -> String {
    let d = local(ms);
    format!("{} {}", LONG[d.month as usize], d.year)
}

pub fn short_month(m: u8) -> &'static str {
    MONTHS[m as usize % 12]
}
/// As [`month`] says it.
pub fn long_month(year: i32, m: u8) -> String {
    format!("{} {year}", LONG[m as usize % 12])
}

/// As short as can be: "14:02", "Wed", "12 Dec", "2025".
pub fn brief(ms: i64, now: i64) -> String {
    let (d, n) = (local(ms), local(now));
    if d.date() == n.date() {
        d.clock()
    } else if now > ms && now - ms < 6 * 86_400_000 {
        WEEK[d.week as usize].into()
    } else if d.year == n.year {
        format!("{} {}", d.day, MONTHS[d.month as usize])
    } else {
        format!("{} {}", MONTHS[d.month as usize], d.year)
    }
}

/// "18 Dec 2026, 14:02"
pub fn full(ms: i64) -> String {
    let d = local(ms);
    format!("{} {} {}, {}", d.day, MONTHS[d.month as usize], d.year, d.clock())
}

/// For the name of a file: it sorts by itself.
pub fn stamp(ms: i64) -> String {
    let d = local(ms);
    format!("{}-{:02}-{:02} {:02}.{:02}.{:02}", d.year, d.month + 1, d.day, d.hour, d.minute, ms.div_euclid(1000).rem_euclid(60))
}

pub fn kind_icon(k: Kind) -> Ic {
    match k {
        Kind::Video => Ic::Film,
        Kind::Picture => Ic::Photo,
        Kind::Sound => Ic::Music,
        Kind::Document | Kind::Other => Ic::Doc,
        Kind::Archive => Ic::Pack,
        Kind::Code => Ic::Code,
    }
}

pub fn kind_colour(k: Kind) -> Color32 {
    COLOURS[match k {
        Kind::Video => 1,
        Kind::Picture => 2,
        Kind::Sound => 6,
        Kind::Document => 5,
        Kind::Archive => 3,
        Kind::Code => 4,
        Kind::Other => 7,
    }]
}

pub fn kind_name(k: Kind) -> &'static str {
    match k {
        Kind::Video => "Video",
        Kind::Picture => "Photo",
        Kind::Sound => "Music",
        Kind::Document => "Document",
        Kind::Archive => "Archive",
        Kind::Code => "Code",
        Kind::Other => "File",
    }
}

/// A folder's picture going by its name. Whole words only, or "from" has a
/// "rom" in it; the longer ones may go on, as in "wallpapers".
fn guess(name: &str) -> Ic {
    let n = name.to_lowercase();
    let words: Vec<&str> = n.split(|c: char| !c.is_alphanumeric()).map(|w| w.strip_prefix("ال").unwrap_or(w)).filter(|w| !w.is_empty()).collect();
    let has = |l: &[&str]| l.iter().any(|k| words.iter().any(|w| w == k || w.strip_suffix('s') == Some(k) || (k.chars().count() > 4 && w.starts_with(k))));
    if has(&["photo", "picture", "pic", "image", "camera", "dcim", "wallpaper", "screenshot", "صور", "كاميرا"]) {
        Ic::Photo
    } else if has(&["film", "movie", "video", "footage", "anime", "series", "clip", "أفلام", "افلام", "فيديو", "مسلسلات", "انمي", "أنمي"]) {
        Ic::Film
    } else if has(&["music", "song", "audio", "podcast", "موسيقى", "أغاني", "اغاني"]) {
        Ic::Music
    } else if has(&["game", "gaming", "save", "minecraft", "emulat", "rom", "ألعاب", "العاب", "عاب"]) {
        Ic::Game
    } else if has(&["lecture", "course", "school", "uni", "univers", "study", "studies", "class", "classes", "exam", "homework", "جامعة", "محاضرات", "مدرسة", "دراسة"]) {
        Ic::Cap
    } else if has(&["book", "manga", "novel", "epub", "كتب"]) {
        Ic::Book
    } else if has(&["code", "project", "repo", "src", "مشاريع"]) {
        Ic::Code
    } else if has(&["doc", "document", "paper", "scan", "invoice", "note", "مستندات", "وثائق", "ملاحظات"]) {
        Ic::Doc
    } else if has(&["backup", "archive", "install", "old", "أرشيف", "ارشيف"]) {
        Ic::Pack
    } else {
        Ic::Folder
    }
}

/// The colour and picture of a folder: chosen, or guessed from its name.
pub fn folder(i: &Item) -> (Color32, Ic) {
    let icons = super::theme::FOLDER_ICONS;
    if let Some((c, p)) = i.look {
        return (COLOURS[c as usize % 8], icons[p as usize % icons.len()]);
    }
    let ic = guess(&i.name);
    let sum = i.name.bytes().fold(7u32, |h, b| h.wrapping_mul(31).wrapping_add(b as u32));
    (COLOURS[(sum % 8) as usize], ic)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn percents_never_run_ahead() {
        assert_eq!([percent(0, 10), percent(999, 1000), percent(5, 5), percent(0, 0)], ["0%", "99%", "100%", "100%"]);
        assert_eq!([percent(13_900_000, 1_000_000_000), percent(4_999_999_999, 5_000_000_000)], ["1.3%", "99.9%"]);
    }

    #[test]
    fn folder_names_are_understood() {
        let g = |n: &str| format!("{:?}", guess(n));
        for (name, ic) in [("New from Dolphin", Ic::Folder), ("SNES roms", Ic::Game), ("Wallpapers", Ic::Photo), ("صور العائلة", Ic::Photo), ("الأفلام", Ic::Film), ("ألعاب", Ic::Game), ("University", Ic::Cap), ("Unicorns", Ic::Folder), ("Holiday 2024", Ic::Folder), ("my_docs", Ic::Doc), ("Community", Ic::Folder), ("game-saves", Ic::Game)] {
            assert_eq!(g(name), format!("{ic:?}"), "{name}");
        }
    }
    #[test]
    fn numbers_read_well() {
        assert_eq!([size(0), size(1), size(999), size(84_000), size(5_100_000_000), size(212_000_000), size(999_999), size(1_100_000_000_000)], ["0 bytes", "1 byte", "999 bytes", "84 KB", "5.1 GB", "212 MB", "1.0 MB", "1.10 TB"]);
        assert_eq!(part_of(2_100_000_000, 3_400_000_000), "2.1 of 3.4 GB");
        assert_eq!(part_of(900_000, 3_400_000_000), "900 KB of 3.4 GB");
        assert_eq!(count(5032, "file", "files"), "5,032 files");
        assert_eq!((length(67), length(5530)), ("1:07".into(), "1:32:10".into()));
        assert_eq!(wait(700_000), "8 days");
    }
}
