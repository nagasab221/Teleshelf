//! What each system does its own way. Everything else asks here, and both
//! sides answer to the same names.

use std::borrow::Cow;

#[cfg(unix)]
mod unix;
#[cfg(unix)]
pub use unix::*;

#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub use windows::*;

/// Why the password store doesn't give out the keys, where the person can do
/// something about it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shut {
    /// It asked for its password and didn't get it.
    Locked,
    /// None is running, and none could be started.
    Missing,
}

impl std::fmt::Display for Shut {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str(match self {
            Shut::Locked => "the password store is locked",
            Shut::Missing => "no password store is running",
        })
    }
}
impl std::error::Error for Shut {}

/// A moment on the clock on the wall.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Clock {
    pub year: i32,
    /// From 0.
    pub month: u8,
    pub day: u8,
    /// From Sunday.
    pub week: u8,
    pub hour: u8,
    pub minute: u8,
}

/// The name a file gets on this computer's disk. The shelf allows what Linux
/// allows, and names come from other people too, so whatever would mean
/// something else here has to go: it mustn't lead out of its folder.
pub fn disk_name(name: &str) -> Cow<'_, str> {
    if cfg!(windows) { windows_name(name) } else { Cow::Borrowed(name) }
}

/// What Windows can have as a name. Told apart from [`disk_name`] so that it's
/// tested everywhere.
pub fn windows_name(name: &str) -> Cow<'_, str> {
    let bad = |c: char| matches!(c, '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|') || (c as u32) < 32;
    // Dots and spaces at the end are dropped by most programs, so two names
    // would be one.
    let end = name.trim_end_matches(['.', ' ']).len();
    // Devices, with any ending: "NUL.txt" is one as well.
    let stem = name.split('.').next().unwrap_or("").trim_end().to_ascii_uppercase();
    let device = matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$") || (["COM", "LPT"].iter().any(|d| stem.starts_with(d)) && matches!(&stem[3..], "0" | "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"));
    let long = name.encode_utf16().count() > 255;
    if end == name.len() && !device && !long && !name.is_empty() && !name.contains(bad) {
        return Cow::Borrowed(name);
    }
    let mut s = String::with_capacity(name.len() + 1);
    if device {
        s.push('_');
    }
    s.extend(name.char_indices().map(|(at, c)| if bad(c) || at >= end { '_' } else { c }));
    // The ending says what it is, so it stays.
    let count = |s: &str| s.encode_utf16().count();
    if count(&s) > 255 {
        let tail = s.rfind('.').filter(|at| *at > 0 && count(&s[*at..]) <= 16).map(|at| s.split_off(at)).unwrap_or_default();
        while count(&s) + count(&tail) > 255 {
            s.pop();
        }
        s += &tail;
    }
    if s.is_empty() {
        s.push('_');
    }
    Cow::Owned(s)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_cannot_lead_anywhere_on_windows() {
        for good in ["a.txt", "ملف.pdf", "a b", ".hidden", "console.txt", "COM10", "comet", "CO", "a'b&c%d", "LPT"] {
            assert!(matches!(windows_name(good), Cow::Borrowed(_)), "{good}");
        }
        for (bad, good) in [
            ("..\\..\\x.bat", ".._.._x.bat"),
            ("C:\\x", "C__x"),
            ("a:b", "a_b"),
            ("a/b", "a_b"),
            ("..", "__"),
            (".", "_"),
            ("", "_"),
            ("a. .", "a___"),
            ("a ", "a_"),
            ("nul", "_nul"),
            ("Con.txt", "_Con.txt"),
            ("aux .c", "_aux .c"),
            ("com1.log", "_com1.log"),
            ("LPT²", "_LPT²"),
            ("what?*<>|\"", "what______"),
            ("a\tb\n", "a_b_"),
        ] {
            assert_eq!(windows_name(bad), good);
            // What came out is good as it is.
            assert_eq!(windows_name(good), good);
        }
        let long = windows_name(&format!("{}.mkv", "é".repeat(300))).into_owned();
        assert!(long.encode_utf16().count() == 255 && long.ends_with("é.mkv"));
        assert_eq!(windows_name(&"😀".repeat(200)).encode_utf16().count(), 254);
    }

    #[test]
    fn paths_come_back_from_the_database() {
        for p in ["/a b/ع.pdf", "C:\\Users\\é\\x", "", "😀"] {
            assert_eq!(path_of(bytes_of(p.as_ref())), std::path::Path::new(p));
        }
    }

    #[test]
    fn files_are_read_and_written_anywhere() {
        let d = crate::test_dir();
        let p = d.path().join("f");
        let f = std::fs::File::options().read(true).write(true).create(true).truncate(true).open(&p).unwrap();
        f.write_all_at(b"hello", 3).unwrap();
        f.write_all_at(b"abc", 0).unwrap();
        let mut b = [0; 5];
        f.read_exact_at(&mut b, 3).unwrap();
        assert_eq!(&b, b"hello");
        assert_eq!(f.read_exact_at(&mut b, 4).unwrap_err().kind(), std::io::ErrorKind::UnexpectedEof);
        assert_eq!((f.read_at(&mut b, 6).unwrap(), f.read_at(&mut b, 8).unwrap(), f.read_at(&mut b, 99).unwrap()), (2, 0, 0));
        assert!(free_at(&d.path().join("not/there/yet")).unwrap() > 0);
        let m = std::fs::metadata(&p).unwrap();
        let (s, n) = changed(&m);
        let t = m.modified().unwrap().duration_since(std::time::UNIX_EPOCH).unwrap();
        assert_eq!((s as u64, n as u32), (t.as_secs(), t.subsec_nanos()));
    }

    #[test]
    fn holes_take_no_room() {
        let d = crate::test_dir();
        let p = d.path().join("f");
        let f = std::fs::File::options().read(true).write(true).create(true).truncate(true).open(&p).unwrap();
        make_sparse(&f);
        f.write_all_at(&vec![7; 4 << 20], 0).unwrap();
        f.sync_all().unwrap();
        let full = room(&p, &f.metadata().unwrap());
        punch(&f, 1 << 20, 2 << 20);
        let less = room(&p, &f.metadata().unwrap());
        assert!(less + (1 << 20) <= full, "{less} of {full}");
        let mut b = vec![1; 4 << 20];
        f.read_exact_at(&mut b, 0).unwrap();
        assert!(b[..1 << 20].iter().all(|b| *b == 7) && b[1 << 20..3 << 20].iter().all(|b| *b == 0) && b[3 << 20..].iter().all(|b| *b == 7));
    }

    #[test]
    fn the_clock_is_a_clock() {
        let c = clock(1_700_000_000_000);
        // Whatever the zone, it's that day or the next.
        assert!(c.year == 2023 && c.month == 10 && [14, 15].contains(&c.day) && c.hour < 24, "{c:?}");
        assert_eq!(c.minute % 15, 13);
        assert_eq!(clock(-86_400_000 * 366).year / 10, 196);
    }
}
