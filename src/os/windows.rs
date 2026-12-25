//! Windows 10 and 11.

use super::Clock;
use std::ffi::{OsStr, OsString, c_void};
use std::fs::{File, Metadata};
use std::io::{self, Read, Write};
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::os::windows::fs::MetadataExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle};
use std::os::windows::process::CommandExt;
use std::path::{Component, Path, PathBuf, Prefix};
use std::process::Command;
use std::ptr::{null, null_mut};
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Storage::FileSystem::*;
use windows_sys::Win32::System::Console::{ATTACH_PARENT_PROCESS, AttachConsole, GetStdHandle, STD_OUTPUT_HANDLE};
use windows_sys::Win32::System::IO::DeviceIoControl;
use windows_sys::Win32::System::Pipes::*;
use windows_sys::Win32::System::Registry::*;
use windows_sys::Win32::System::Threading::*;
use windows_sys::Win32::System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTimeEx};
use windows_sys::Win32::UI::Shell::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

pub const FILE_MANAGER: &str = "Explorer";
pub const SHOW_IN: &str = "Show in Explorer";
pub const PANEL: &str = "taskbar";
pub const NO_MPV: &str = "To play videos here, put libmpv-2.dll beside teleshelf.exe. Until then they open with another program.";

/// Ends with a zero, as Windows wants it.
pub fn wide(s: impl AsRef<OsStr>) -> Vec<u16> {
    s.as_ref().encode_wide().chain([0]).collect()
}
/// A path of any length.
fn wide_path(p: &Path) -> Vec<u16> {
    let w = wide(p);
    if w.len() < 248 || w.starts_with(&[b'\\' as u16, b'\\' as u16]) || !p.is_absolute() {
        return w;
    }
    let p = p.as_os_str().encode_wide().map(|c| if c == b'/' as u16 { b'\\' as u16 } else { c });
    "\\\\?\\".encode_utf16().chain(p).chain([0]).collect()
}

// ---- paths ----

/// For the database, and for telling another Teleshelf. Almost always plain
/// text; a name that isn't comes as its numbers, marked by a byte that text
/// can't have.
pub fn bytes_of(p: &Path) -> Vec<u8> {
    match p.to_str() {
        Some(s) => s.as_bytes().to_vec(),
        None => [0xff].into_iter().chain(p.as_os_str().encode_wide().flat_map(|c| format!("{c:04x}").into_bytes())).collect(),
    }
}
pub fn path_of(b: Vec<u8>) -> PathBuf {
    match String::from_utf8(b) {
        Ok(s) => s.into(),
        Err(e) => {
            let w: Vec<u16> = e.as_bytes()[1..].chunks(4).filter_map(|c| u16::from_str_radix(std::str::from_utf8(c).ok()?, 16).ok()).collect();
            OsString::from_wide(&w).into()
        }
    }
}

fn known(var: &str, or: &str) -> PathBuf {
    std::env::var_os(var).map(PathBuf::from).filter(|p| p.is_absolute()).unwrap_or_else(|| home().join(or))
}
pub fn home() -> PathBuf {
    std::env::home_dir().filter(|p| p.is_absolute()).unwrap_or_else(|| "C:\\".into())
}
pub fn config_dir() -> PathBuf {
    known("APPDATA", "AppData\\Roaming").join("Teleshelf")
}
/// The cache is large, so it doesn't travel with the profile.
pub fn data_dir() -> PathBuf {
    known("LOCALAPPDATA", "AppData\\Local").join("Teleshelf")
}
pub fn brief_dir() -> Option<PathBuf> {
    None
}
/// The one true path of something that's there, without the `\\?\` that
/// people and many programs don't know.
pub fn real(p: &Path) -> io::Result<PathBuf> {
    let p = std::fs::canonicalize(p)?;
    let mut parts = p.components();
    let Some(Component::Prefix(first)) = parts.next() else { return Ok(p) };
    let mut to = match first.kind() {
        Prefix::VerbatimDisk(d) => PathBuf::from(format!("{}:\\", d as char)),
        Prefix::VerbatimUNC(server, share) => {
            let mut s = OsString::from("\\\\");
            s.push(server);
            s.push("\\");
            s.push(share);
            s.push("\\");
            s.into()
        }
        _ => return Ok(p),
    };
    for c in parts {
        if let Component::Normal(n) = c {
            // Only the long way there leads to such a name.
            if n.to_str().is_none_or(|n| matches!(super::windows_name(n), std::borrow::Cow::Owned(_))) {
                return Ok(p);
            }
            to.push(n);
        }
    }
    Ok(to)
}
/// Where the installer puts the program.
pub fn installed() -> Option<PathBuf> {
    Some(known("LOCALAPPDATA", "AppData\\Local").join("Programs\\Teleshelf\\teleshelf.exe"))
}

// ---- files ----

/// Reading and writing at a place, whoever else uses the file.
pub trait FileExt {
    fn read_at(&self, buf: &mut [u8], at: u64) -> io::Result<usize>;
    fn read_exact_at(&self, buf: &mut [u8], at: u64) -> io::Result<()>;
    fn write_all_at(&self, buf: &[u8], at: u64) -> io::Result<()>;
}

impl FileExt for File {
    fn read_at(&self, buf: &mut [u8], at: u64) -> io::Result<usize> {
        use std::os::windows::fs::FileExt;
        match self.seek_read(buf, at) {
            Err(e) if e.raw_os_error() == Some(ERROR_HANDLE_EOF as i32) => Ok(0),
            r => r,
        }
    }
    fn read_exact_at(&self, mut buf: &mut [u8], mut at: u64) -> io::Result<()> {
        while !buf.is_empty() {
            match self.read_at(buf, at) {
                Ok(0) => return Err(io::ErrorKind::UnexpectedEof.into()),
                Ok(n) => {
                    buf = &mut buf[n..];
                    at += n as u64;
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => return Err(e),
            }
        }
        Ok(())
    }
    fn write_all_at(&self, mut buf: &[u8], mut at: u64) -> io::Result<()> {
        use std::os::windows::fs::FileExt;
        while !buf.is_empty() {
            match self.seek_write(buf, at) {
                Ok(0) => return Err(io::ErrorKind::WriteZero.into()),
                Ok(n) => {
                    buf = &buf[n..];
                    at += n as u64;
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => return Err(e),
            }
        }
        Ok(())
    }
}

/// From 1601, in steps of 100 nanoseconds, to 1970.
const EPOCH: i64 = 116_444_736_000_000_000;

/// When a file was changed, in seconds and nanoseconds since 1970.
pub fn changed(m: &Metadata) -> (i64, i64) {
    let t = m.last_write_time() as i64 - EPOCH;
    (t.div_euclid(10_000_000), t.rem_euclid(10_000_000) * 100)
}
/// When a file was used, in seconds.
pub fn used(m: &Metadata) -> u64 {
    ((m.last_access_time() as i64 - EPOCH) / 10_000_000).max(0) as u64
}
/// The bytes it takes up on the disk.
pub fn room(p: &Path, m: &Metadata) -> u64 {
    let (w, mut high) = (wide_path(p), 0);
    // SAFETY: a path that ends, and a place for a number.
    let low = unsafe { GetCompressedFileSizeW(w.as_ptr(), &mut high) };
    // SAFETY: only asks.
    if low == INVALID_FILE_SIZE && unsafe { GetLastError() } != 0 { m.len() } else { (high as u64) << 32 | low as u64 }
}
/// Room left on the disk a path is on, or will be on.
pub fn free_at(p: &Path) -> Option<u64> {
    let p = p.ancestors().find(|p| p.is_dir())?;
    let mut free = 0;
    // SAFETY: a path that ends, and a place for a number.
    (unsafe { GetDiskFreeSpaceExW(wide_path(p).as_ptr(), &mut free, null_mut(), null_mut()) } != 0).then_some(free)
}

const FSCTL_SET_SPARSE: u32 = 0x900c4;
const FSCTL_SET_ZERO_DATA: u32 = 0x980c8;

fn control(f: &File, what: u32, with: &[i64]) {
    let mut n = 0;
    // SAFETY: the length is that of what's handed over; nothing comes back.
    unsafe { DeviceIoControl(f.as_raw_handle(), what, if with.is_empty() { null() } else { with.as_ptr().cast() }, size_of_val(with) as u32, null_mut(), 0, &mut n, null_mut()) };
}
/// So that parts that were never written take no room. Otherwise writing at
/// the end of a large file would first fill all before it with zeros.
pub fn make_sparse(f: &File) {
    control(f, FSCTL_SET_SPARSE, &[]);
}
/// Gives the room of this piece back; it reads as zeros then.
pub fn punch(f: &File, from: u64, len: u64) {
    control(f, FSCTL_SET_ZERO_DATA, &[from as i64, (from + len) as i64]);
}
/// Makes a new file. In a person's own folders nobody else may read anyway.
pub fn make_file(p: &Path, _private: bool) -> io::Result<File> {
    File::options().write(true).create_new(true).open(p)
}

// ---- time ----

pub fn clock(ms: i64) -> Clock {
    let t = ms.saturating_mul(10_000).saturating_add(EPOCH).max(0) as u64;
    let t = FILETIME { dwLowDateTime: t as u32, dwHighDateTime: (t >> 32) as u32 };
    let mut utc = SYSTEMTIME::default();
    let mut s = SYSTEMTIME::default();
    // SAFETY: plain structs, filled by the calls. It goes by the rules of that
    // year, summer time and all.
    unsafe {
        FileTimeToSystemTime(&t, &mut utc);
        if SystemTimeToTzSpecificLocalTimeEx(null(), &utc, &mut s) == 0 {
            s = utc;
        }
    }
    Clock { year: s.wYear as i32, month: (s.wMonth as u8).saturating_sub(1), day: s.wDay as u8, week: s.wDayOfWeek as u8, hour: s.wHour as u8, minute: s.wMinute as u8 }
}

// ---- other programs ----

/// A program that works out of sight: without this, each opens a black
/// window for a moment.
pub fn quiet(what: &str) -> Command {
    let mut c = Command::new(what);
    c.creation_flags(CREATE_NO_WINDOW);
    c
}
/// Unpacks things. Windows has its own; another one that's found first, such as
/// that of Git, takes the colon in a path for the name of a computer.
pub fn tar() -> Command {
    let system = std::env::var_os("SystemRoot").map_or_else(|| "C:\\Windows".into(), PathBuf::from);
    let mut c = Command::new(system.join("System32\\tar.exe"));
    c.creation_flags(CREATE_NO_WINDOW);
    c
}
/// The same, giving way to everything else.
pub fn patient(what: &str) -> Command {
    let mut c = Command::new(what);
    c.creation_flags(CREATE_NO_WINDOW | IDLE_PRIORITY_CLASS);
    c
}

/// Whether opening it would run it.
pub fn runs(p: &Path) -> bool {
    let Some(end) = p.extension() else { return false };
    let mut e = OsString::from(".");
    e.push(end);
    // SAFETY: text that ends.
    unsafe { AssocIsDangerous(wide(e).as_ptr()) != 0 }
}

/// Opens a file, folder or address in the program meant for it. Programs
/// aren't started: anybody can forward one to a channel. They're shown in
/// Explorer, where Windows asks first.
pub fn open_outside(what: impl AsRef<OsStr>) {
    let what = what.as_ref().to_os_string();
    let p = PathBuf::from(&what);
    if p.is_absolute() && !p.is_dir() && runs(&p) {
        return reveal(&p);
    }
    // The other program may take its time.
    std::thread::spawn(move || {
        let what = if p.is_absolute() { wide(what.to_string_lossy().replace('/', "\\")) } else { wide(what) };
        // SAFETY: a plain struct that names its own size, and texts that live
        // longer than the call.
        unsafe {
            use windows_sys::Win32::System::Com::*;
            CoInitializeEx(null(), (COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) as u32);
            let mut i: SHELLEXECUTEINFOW = std::mem::zeroed();
            i.cbSize = size_of::<SHELLEXECUTEINFOW>() as u32;
            i.fMask = SEE_MASK_NOASYNC;
            i.lpFile = what.as_ptr();
            i.nShow = SW_SHOWNORMAL;
            if ShellExecuteExW(&mut i) == 0 {
                eprintln!("teleshelf: it couldn't be opened: {}", io::Error::last_os_error());
            }
            CoUninitialize();
        }
    });
}

/// Opens the file manager with this file chosen.
pub fn reveal(p: &Path) {
    let mut a = OsString::from("/select,\"");
    a.push(p.to_string_lossy().replace('/', "\\"));
    a.push("\"");
    let _ = Command::new("explorer.exe").raw_arg(a).spawn();
}

/// Tells Explorer that something in this folder changed.
pub fn folder_changed(p: &Path) {
    // SAFETY: a path that ends; it's copied before the call returns.
    unsafe { SHChangeNotify(SHCNE_UPDATEDIR as i32, SHCNF_PATHW | SHCNF_FLUSHNOWAIT, wide(p).as_ptr().cast(), null()) };
}

/// Rights for this person and the system, and nobody else.
pub fn only_me() -> io::Result<String> {
    use windows_sys::Win32::Security::Authorization::ConvertSidToStringSidW;
    use windows_sys::Win32::Security::{GetTokenInformation, TOKEN_QUERY, TOKEN_USER, TokenUser};
    let mut b = [0u64; 32];
    // SAFETY: the place for the answer is large enough and says how large it
    // is; what Windows made is given back.
    let sid = unsafe {
        let (mut t, mut n, mut s) = (null_mut(), 0, null_mut());
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut t) == 0 {
            return Err(io::Error::last_os_error());
        }
        let ok = GetTokenInformation(t, TokenUser, b.as_mut_ptr().cast(), size_of_val(&b) as u32, &mut n);
        let e = io::Error::last_os_error();
        CloseHandle(t);
        if ok == 0 {
            return Err(e);
        }
        if ConvertSidToStringSidW((*b.as_ptr().cast::<TOKEN_USER>()).User.Sid, &mut s) == 0 {
            return Err(io::Error::last_os_error());
        }
        let l = (0..).take_while(|n| *s.add(*n) != 0).count();
        let sid = String::from_utf16_lossy(std::slice::from_raw_parts(s, l));
        LocalFree(s.cast());
        sid
    };
    Ok(format!("O:{sid}G:{sid}D:P(A;;FA;;;SY)(A;;FA;;;BA)(A;;FA;;;{sid})"))
}

const AFTER: &str = "TELESHELF_AFTER";

/// Before anything else: what the system wants to know about the program.
pub fn begin() {
    // Started from a terminal, it can say something there. Not if someone
    // else is listening already.
    // SAFETY: plain calls, before any other thread starts.
    unsafe {
        if GetStdHandle(STD_OUTPUT_HANDLE).is_null() {
            AttachConsole(ATTACH_PARENT_PROCESS);
        }
    }
    // Comes in the place of one that's about to end.
    if let Some(id) = std::env::var(AFTER).ok().and_then(|s| s.parse().ok()) {
        // SAFETY: as above; the handle is only used here.
        unsafe {
            std::env::remove_var(AFTER);
            let h = OpenProcess(PROCESS_SYNCHRONIZE, 0, id);
            if !h.is_null() {
                WaitForSingleObject(h, 40_000);
                CloseHandle(h);
            }
        }
    }
}

/// Starts the program once this one has ended.
pub fn start_again(mut c: Command) -> io::Error {
    match c.env(AFTER, std::process::id().to_string()).spawn() {
        Ok(_) => io::Error::other("the new one waits for the old one to end"),
        Err(e) => e,
    }
}

// ---- one at a time ----

/// Where wishes come in. The name is this user's.
fn pipe(tag: &str) -> Vec<u16> {
    let who = blake3::hash(home().to_string_lossy().to_lowercase().as_bytes()).to_hex();
    wide(format!("\\\\.\\pipe\\teleshelf{tag}-{}", &who[..16]))
}

/// Tells the one that's running. False if there's none.
pub fn tell(tag: &str, b: &[u8]) -> bool {
    let name = pipe(tag);
    let path = OsString::from_wide(&name[..name.len() - 1]);
    let began = Instant::now();
    loop {
        match File::options().read(true).write(true).open(&path) {
            Ok(mut f) => {
                // It may come to the front, although we were asked.
                // SAFETY: only a number.
                unsafe { AllowSetForegroundWindow(ASFW_ANY) };
                let mut heard = [0];
                return f.write_all(&(b.len() as u32).to_le_bytes()).and_then(|_| f.write_all(b)).and_then(|_| f.read_exact(&mut heard)).is_ok();
            }
            // Others are telling it something, too.
            Err(e) if e.raw_os_error() == Some(ERROR_PIPE_BUSY as i32) && began.elapsed() < Duration::from_secs(20) => {
                // SAFETY: a name that ends.
                unsafe { WaitNamedPipeW(name.as_ptr(), 500) };
            }
            Err(_) => return false,
        }
    }
}

pub struct Ear {
    name: Vec<u16>,
    first: File,
}

impl Ear {
    /// Only one can have it.
    pub fn new(tag: &str) -> Option<Ear> {
        let name = pipe(tag);
        Some(Ear { first: Ear::make(&name, true)?, name })
    }

    /// Who else may use it is up to Windows: other users can't write to it.
    fn make(name: &[u16], first: bool) -> Option<File> {
        // SAFETY: a name that ends; the handle belongs to the file from now on.
        unsafe {
            let h = CreateNamedPipeW(name.as_ptr(), PIPE_ACCESS_DUPLEX | if first { FILE_FLAG_FIRST_PIPE_INSTANCE } else { 0 }, PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS, PIPE_UNLIMITED_INSTANCES, 1 << 12, 1 << 16, 0, null());
            (h != INVALID_HANDLE_VALUE).then(|| File::from_raw_handle(h))
        }
    }

    /// Hears all there is, for as long as the program runs.
    pub fn listen(self, got: impl Fn(Vec<u8>)) {
        let got = &got;
        let mut now = self.first;
        loop {
            // SAFETY: the handle is open.
            let ok = unsafe { ConnectNamedPipe(now.as_raw_handle(), null_mut()) != 0 || GetLastError() == ERROR_PIPE_CONNECTED };
            let next = loop {
                match Ear::make(&self.name, false) {
                    Some(f) => break f,
                    None => std::thread::sleep(Duration::from_millis(100)),
                }
            };
            let mut f = std::mem::replace(&mut now, next);
            if !ok {
                continue;
            }
            // Whoever connects is Teleshelf, too, and says it all at once.
            let mut len = [0; 4];
            let mut b = vec![];
            let all = f.read_exact(&mut len).is_ok() && (&f).take(u32::from_le_bytes(len).min(64 << 20) as u64).read_to_end_of(&mut b, u32::from_le_bytes(len) as usize);
            if all {
                got(b);
                let _ = f.write_all(&[1]);
                // Until it was heard: what's left in a pipe goes with it.
                let _ = f.sync_all();
            }
        }
    }
}

trait ReadAll {
    fn read_to_end_of(self, b: &mut Vec<u8>, len: usize) -> bool;
}
impl<R: Read> ReadAll for R {
    fn read_to_end_of(mut self, b: &mut Vec<u8>, len: usize) -> bool {
        self.read_to_end(b).is_ok() && b.len() == len
    }
}

// ---- the desktop ----

/// A place in this user's part of the registry.
pub struct Key(HKEY);

impl Key {
    pub fn make(at: &str) -> io::Result<Key> {
        let mut k = null_mut();
        // SAFETY: a name that ends, and a place for the handle.
        match unsafe { RegCreateKeyExW(HKEY_CURRENT_USER, wide(at).as_ptr(), 0, null(), 0, KEY_READ | KEY_WRITE, null(), &mut k, null_mut()) } {
            0 => Ok(Key(k)),
            e => Err(io::Error::from_raw_os_error(e as i32)),
        }
    }
    pub fn set(&self, name: &str, v: &str) -> io::Result<()> {
        let v = wide(v);
        // SAFETY: the length is that of the text, with its end.
        match unsafe { RegSetValueExW(self.0, wide(name).as_ptr(), 0, REG_SZ, v.as_ptr().cast(), size_of_val(&v[..]) as u32) } {
            0 => Ok(()),
            e => Err(io::Error::from_raw_os_error(e as i32)),
        }
    }
    pub fn set_number(&self, name: &str, v: u32) -> io::Result<()> {
        // SAFETY: a number is four bytes long.
        match unsafe { RegSetValueExW(self.0, wide(name).as_ptr(), 0, REG_DWORD, (&raw const v).cast(), 4) } {
            0 => Ok(()),
            e => Err(io::Error::from_raw_os_error(e as i32)),
        }
    }
    pub fn unset(&self, name: &str) {
        // SAFETY: a name that ends.
        unsafe { RegDeleteValueW(self.0, wide(name).as_ptr()) };
    }
    /// Takes it away, with all in it.
    pub fn drop_tree(at: &str) {
        // SAFETY: a name that ends.
        unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, wide(at).as_ptr()) };
    }
    pub fn get(at: &str, name: &str) -> Option<String> {
        let (at, name) = (wide(at), wide(name));
        let mut b = vec![0u16; 4096];
        let mut n = size_of_val(&b[..]) as u32;
        // SAFETY: the length is that of the place for it.
        let r = unsafe { RegGetValueW(HKEY_CURRENT_USER, at.as_ptr(), name.as_ptr(), RRF_RT_REG_SZ, null_mut(), b.as_mut_ptr().cast(), &mut n) };
        (r == 0).then(|| String::from_utf16_lossy(&b[..(n as usize / 2).saturating_sub(1)]))
    }
}
impl Drop for Key {
    fn drop(&mut self) {
        // SAFETY: it's ours, and not used after this.
        unsafe { RegCloseKey(self.0) };
    }
}

const CLASSES: &str = "Software\\Classes";
const RUN: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";

/// The two ways to add something, in Explorer's menu.
pub fn set_menu(exe: &Path, on: bool) {
    write_menu(CLASSES, exe, on);
    // SAFETY: tells everybody, with nothing handed over.
    unsafe { SHChangeNotify(SHCNE_ASSOCCHANGED as i32, SHCNF_IDLIST, null(), null()) };
}

fn write_menu(classes: &str, exe: &Path, on: bool) {
    use crate::home::{ONCE, SYNCED};
    let exe = exe.display();
    for (kind, verb, name, with) in [("*", "Once", ONCE, ""), ("Directory", "Once", ONCE, ""), ("Directory", "Sync", SYNCED, "--sync ")] {
        let at = format!("{classes}\\{kind}\\shell\\Teleshelf.{verb}");
        if !on {
            Key::drop_tree(&at);
            continue;
        }
        let r = (|| {
            let k = Key::make(&at)?;
            k.set("", name)?;
            k.set("Icon", &format!("\"{exe}\",0"))?;
            // Without it, the entry is gone as soon as more than 15 are chosen.
            k.set("MultiSelectModel", "Player")?;
            Key::make(&format!("{at}\\command"))?.set("", &format!("\"{exe}\" {with}\"%1\""))
        })();
        if let Err(e) = r {
            eprintln!("teleshelf: Explorer's menu couldn't be changed: {e}");
        }
    }
}

pub fn set_autostart(on: bool) {
    let Ok(k) = Key::make(RUN) else { return };
    if !on {
        return k.unset("Teleshelf");
    }
    if let Ok(exe) = std::env::current_exe() {
        let _ = k.set("Teleshelf", &format!("\"{}\" --hidden", exe.display()));
    }
}

// ---- installing: this file is its own installer ----

const UNINSTALL: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\Teleshelf";

/// Whether it was handed on as an installer: its name says so.
pub fn is_installer() -> bool {
    std::env::current_exe().ok().and_then(|p| Some(p.file_stem()?.to_string_lossy().to_lowercase().contains("setup"))).unwrap_or(false)
}

/// Says something without a window of our own. With `ask`, whether they agree.
pub fn say(words: &str, ask: bool) -> bool {
    // SAFETY: texts that end.
    unsafe { MessageBoxW(null_mut(), wide(words).as_ptr(), wide("Teleshelf").as_ptr(), MB_SETFOREGROUND | if ask { MB_OKCANCEL | MB_ICONQUESTION } else { MB_OK | MB_ICONINFORMATION }) == IDOK }
}

/// What a small window says while something goes on.
#[derive(Clone, PartialEq)]
pub struct Note {
    pub head: String,
    pub body: String,
    /// How far it is, from 0 to 1.
    pub part: f32,
}

/// Shows how something goes on, above the other windows but without taking the
/// keyboard, until `look` has nothing to say any more. Comes back then, or
/// when it's put away; true if `stop` was pressed.
pub fn progress(stop: &str, look: impl Fn() -> Option<Note>) -> bool {
    use windows_sys::Win32::Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTOPRIMARY, MONITORINFO, MonitorFromWindow};
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::UI::Controls::*;
    const STOP: i32 = 100;
    const HIDE: i32 = 101;

    struct Shown<'a> {
        look: &'a dyn Fn() -> Option<Note>,
        last: Note,
        /// The window that's being used.
        front: HWND,
    }

    /// In the corner where Windows says such things too, on the screen that's
    /// being used.
    unsafe fn place(h: HWND, of: HWND) {
        // SAFETY: plain calls with room for what they give.
        unsafe {
            let mut m = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..std::mem::zeroed() };
            let mut r = std::mem::zeroed::<RECT>();
            if GetMonitorInfoW(MonitorFromWindow(of, MONITOR_DEFAULTTOPRIMARY), &mut m) != 0 && GetWindowRect(h, &mut r) != 0 {
                let (x, y) = (m.rcWork.right - (r.right - r.left) - 16, m.rcWork.bottom - (r.bottom - r.top) - 16);
                SetWindowPos(h, HWND_TOPMOST, x.max(m.rcWork.left), y.max(m.rcWork.top), 0, 0, SWP_NOSIZE | SWP_NOACTIVATE);
            }
        }
    }

    unsafe extern "system" fn told(h: HWND, what: u32, _: WPARAM, _: LPARAM, s: isize) -> i32 {
        // SAFETY: it's what was handed over below, and only used on this
        // thread; the texts live until the calls are over.
        unsafe {
            let s = &mut *(s as *mut Shown);
            match what as i32 {
                // Whatever is typed is meant for somebody else.
                TDN_DIALOG_CONSTRUCTED => {
                    SetWindowLongPtrW(h, GWL_EXSTYLE, GetWindowLongPtrW(h, GWL_EXSTYLE) | WS_EX_NOACTIVATE as isize);
                }
                TDN_CREATED => {
                    SendMessageW(h, TDM_SET_PROGRESS_BAR_RANGE as u32, 0, 1000 << 16);
                    SendMessageW(h, TDM_SET_PROGRESS_BAR_POS as u32, (s.last.part * 1000.0) as usize, 0);
                    place(h, s.front);
                    if GetForegroundWindow() == h && !s.front.is_null() {
                        SetForegroundWindow(s.front);
                    }
                }
                TDN_TIMER => {
                    let Some(n) = (s.look)() else {
                        SendMessageW(h, TDM_CLICK_BUTTON as u32, IDCANCEL as usize, 0);
                        return 0;
                    };
                    if n.head != s.last.head {
                        SendMessageW(h, TDM_SET_ELEMENT_TEXT as u32, TDE_MAIN_INSTRUCTION as usize, wide(&n.head).as_ptr() as isize);
                        place(h, h);
                    }
                    if n.body != s.last.body {
                        SendMessageW(h, TDM_UPDATE_ELEMENT_TEXT as u32, TDE_CONTENT as usize, wide(&n.body).as_ptr() as isize);
                    }
                    SendMessageW(h, TDM_SET_PROGRESS_BAR_POS as u32, (n.part * 1000.0) as usize, 0);
                    s.last = n;
                }
                _ => {}
            }
            0
        }
    }

    let Some(first) = look() else { return false };
    let (title, head, body, stop, hide) = (wide("Teleshelf"), wide(&first.head), wide(&first.body), wide(stop), wide("Hide"));
    let buttons = [TASKDIALOG_BUTTON { nButtonID: STOP, pszButtonText: stop.as_ptr() }, TASKDIALOG_BUTTON { nButtonID: HIDE, pszButtonText: hide.as_ptr() }];
    // SAFETY: only asks.
    let mut s = Shown { look: &look, last: first, front: unsafe { GetForegroundWindow() } };
    let mut pressed = 0;
    // SAFETY: Windows has had this for long, but only gives it to programs that
    // say so in their manifest, so it's looked for. All it's handed lives
    // until it comes back.
    unsafe {
        type Dialog = unsafe extern "system" fn(*const TASKDIALOGCONFIG, *mut i32, *mut i32, *mut i32) -> i32;
        let Ok(l) = libloading::Library::new("comctl32.dll") else { return false };
        let Ok(dialog) = l.get::<Dialog>(b"TaskDialogIndirect\0") else { return false };
        let c = TASKDIALOGCONFIG {
            cbSize: size_of::<TASKDIALOGCONFIG>() as u32,
            hInstance: GetModuleHandleW(null()),
            dwFlags: TDF_ALLOW_DIALOG_CANCELLATION | TDF_CALLBACK_TIMER | TDF_SHOW_PROGRESS_BAR | TDF_NO_SET_FOREGROUND | TDF_CAN_BE_MINIMIZED,
            pszWindowTitle: title.as_ptr(),
            // The program's own icon.
            Anonymous1: TASKDIALOGCONFIG_0 { pszMainIcon: 1 as *const u16 },
            pszMainInstruction: head.as_ptr(),
            pszContent: body.as_ptr(),
            cButtons: 2,
            pButtons: buttons.as_ptr(),
            nDefaultButton: HIDE,
            pfCallback: Some(told),
            lpCallbackData: &raw mut s as isize,
            ..Default::default()
        };
        dialog(&c, &mut pressed, null_mut(), null_mut());
    }
    pressed == STOP
}

/// What a running program calls itself, if somebody may be waiting for it:
/// not for services, and not for those that show how far they are themselves
/// or only look at files in passing.
pub fn program(pid: u32) -> Option<String> {
    use windows_sys::Win32::System::RemoteDesktop::ProcessIdToSessionId;
    const NOT: [&str; 14] = ["explorer", "dllhost", "prevhost", "searchprotocolhost", "searchfilterhost", "searchindexer", "msmpeng", "cmd", "powershell", "pwsh", "robocopy", "xcopy", "bash", "conhost"];
    if pid == std::process::id() && !cfg!(test) {
        return None;
    }
    let mut b = [0u16; 1024];
    let mut n = b.len() as u32;
    // SAFETY: plain calls with room for what they give; the handle is closed.
    unsafe {
        let (mut its, mut ours) = (0, 0);
        if ProcessIdToSessionId(pid, &mut its) == 0 || ProcessIdToSessionId(std::process::id(), &mut ours) == 0 || its != ours {
            return None;
        }
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if h.is_null() {
            return None;
        }
        let ok = QueryFullProcessImageNameW(h, PROCESS_NAME_WIN32, b.as_mut_ptr(), &mut n);
        CloseHandle(h);
        if ok == 0 {
            return None;
        }
    }
    let exe = PathBuf::from(OsString::from_wide(&b[..n as usize]));
    let stem = exe.file_stem()?.to_string_lossy().into_owned();
    if NOT.contains(&stem.to_lowercase().as_str()) {
        return None;
    }
    Some(described(&exe).unwrap_or(stem))
}

/// The name a program carries in itself, such as "Telegram Desktop".
fn described(exe: &Path) -> Option<String> {
    let p = wide_path(exe);
    // SAFETY: the pieces found lie in `b`, and are as long as it says.
    unsafe {
        let n = GetFileVersionInfoSizeW(p.as_ptr(), null_mut());
        // In whole words, as numbers are read from it.
        let mut b = vec![0u32; (n as usize).div_ceil(4)];
        if n == 0 || GetFileVersionInfoW(p.as_ptr(), 0, n, b.as_mut_ptr().cast()) == 0 {
            return None;
        }
        let find = |what: &str| {
            let (mut at, mut len) = (null_mut::<c_void>(), 0u32);
            (VerQueryValueW(b.as_ptr().cast(), wide(what).as_ptr(), &mut at, &mut len) != 0 && len > 0 && !at.is_null()).then_some((at, len))
        };
        let (l, bytes) = find("\\VarFileInfo\\Translation")?;
        if bytes < 4 {
            return None;
        }
        let l = std::slice::from_raw_parts(l.cast::<u16>(), 2);
        let (s, len) = find(&format!("\\StringFileInfo\\{:04x}{:04x}\\FileDescription", l[0], l[1]))?;
        let s = String::from_utf16_lossy(std::slice::from_raw_parts(s.cast::<u16>(), len as usize));
        let s = s.trim_end_matches('\0').trim();
        (!s.is_empty() && s.chars().count() <= 40).then(|| s.into())
    }
}

fn shortcut() -> PathBuf {
    known("APPDATA", "AppData\\Roaming").join("Microsoft\\Windows\\Start Menu\\Programs\\Teleshelf.lnk")
}

/// Lets a running one finish its work, and waits until its file is free.
fn stop(exe: &Path) {
    if tell("", b"quit") {
        let began = Instant::now();
        while exe.exists() && File::options().write(true).open(exe).is_err() && began.elapsed() < Duration::from_secs(25) {
            std::thread::sleep(Duration::from_millis(200));
        }
    }
}

/// What earlier updates left, as a program that runs can't be deleted.
pub fn sweep() {
    let Some(dir) = installed().and_then(|p| Some(p.parent()?.to_path_buf())) else { return };
    for f in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        if f.file_name().to_string_lossy().starts_with("teleshelf-old-") {
            let _ = std::fs::remove_file(f.path());
        }
    }
}

/// Puts this file in its place, for this user only. An update leaves the one
/// that's running alone: it starts again by itself.
pub fn install(update: bool) -> io::Result<PathBuf> {
    let (from, to) = (std::env::current_exe()?, installed().ok_or(io::ErrorKind::NotFound)?);
    let dir = to.parent().expect("it's in a folder");
    std::fs::create_dir_all(dir)?;
    if !update {
        stop(&to);
    }
    sweep();
    if from != to {
        let new = dir.join("teleshelf-new.exe");
        std::fs::copy(&from, &new)?;
        // What came from the internet asks each time it's started. This one
        // was agreed to.
        let _ = std::fs::remove_file(dir.join("teleshelf-new.exe:Zone.Identifier"));
        // One that runs can be renamed, but not replaced.
        let old = dir.join(format!("teleshelf-old-{}.exe", std::process::id()));
        let had = to.exists();
        if had {
            std::fs::rename(&to, &old)?;
        }
        if let Err(e) = std::fs::rename(&new, &to) {
            if had {
                let _ = std::fs::rename(&old, &to);
            }
            return Err(e);
        }
        let _ = std::fs::remove_file(old);
    }
    // Windows' own way to make a shortcut. The paths go beside the words, so
    // that nothing in them can be taken for a command.
    let link = shortcut();
    if let Some(d) = link.parent() {
        std::fs::create_dir_all(d)?;
    }
    let _ = quiet("powershell.exe").args(["-NoProfile", "-NonInteractive", "-Command", "$s = (New-Object -ComObject WScript.Shell).CreateShortcut($env:TS_LINK); $s.TargetPath = $env:TS_EXE; $s.WorkingDirectory = $env:TS_DIR; $s.Description = 'Your files, encrypted, in your own private Telegram channel'; $s.Save()"]).env("TS_LINK", &link).env("TS_EXE", &to).env("TS_DIR", dir).output();
    let k = Key::make(UNINSTALL)?;
    let exe = to.display();
    k.set("DisplayName", "Teleshelf")?;
    k.set("DisplayVersion", env!("CARGO_PKG_VERSION"))?;
    k.set("Publisher", "Teleshelf")?;
    k.set("DisplayIcon", &format!("{exe},0"))?;
    k.set("InstallLocation", &dir.display().to_string())?;
    k.set("URLInfoAbout", env!("CARGO_PKG_REPOSITORY"))?;
    k.set("UninstallString", &format!("\"{exe}\" --remove"))?;
    k.set_number("EstimatedSize", (std::fs::metadata(&to)?.len() / 1024) as u32)?;
    k.set_number("NoModify", 1)?;
    k.set_number("NoRepair", 1)?;
    Ok(to)
}

/// Takes it off again. The shelf's own files stay as they are.
pub fn remove() -> io::Result<()> {
    let to = installed().ok_or(io::ErrorKind::NotFound)?;
    stop(&to);
    set_menu(&to, false);
    set_autostart(false);
    let _ = std::fs::remove_file(shortcut());
    Key::drop_tree(UNINSTALL);
    sweep();
    let dir = to.parent().expect("it's in a folder").to_path_buf();
    if std::env::current_exe().is_ok_and(|e| e == to) {
        // It can't delete itself, but it can step aside. Windows' own shell
        // does the rest once this has ended.
        let aside = std::env::temp_dir().join(format!("teleshelf-old-{}.exe", std::process::id()));
        if std::fs::rename(&to, &aside).is_ok() {
            let _ = quiet("cmd.exe").raw_arg("/d /c ping -n 4 127.0.0.1 >nul & del /f /q \"%TS_OLD%\"").env("TS_OLD", &aside).spawn();
        }
    } else {
        std::fs::remove_file(&to)?;
    }
    // Only if there's nothing of the person's own beside it.
    let _ = std::fs::remove_dir(dir);
    Ok(())
}

/// Puts a picture on the desktop. Waits for it: not for the window's thread.
pub fn set_wallpaper(picture: &Path) -> Result<(), &'static str> {
    let w = wide(picture.to_string_lossy().replace('/', "\\"));
    // SAFETY: a path that ends; Windows makes a copy of the picture.
    let ok = unsafe { SystemParametersInfoW(SPI_SETDESKWALLPAPER, 0, w.as_ptr() as *mut c_void, SPIF_UPDATEINIFILE | SPIF_SENDCHANGE) };
    if ok != 0 { Ok(()) } else { Err("The desktop didn't take the wallpaper.") }
}

/// Windows' own password store, the Credential Manager.
pub mod store {
    use super::wide;
    use std::io;
    use std::ptr::null_mut;
    use windows_sys::Win32::Foundation::ERROR_NOT_FOUND;
    use windows_sys::Win32::Security::Credentials::*;

    fn target(name: &str) -> Vec<u16> {
        wide(format!("Teleshelf/{name}"))
    }

    /// It never asks for anything here.
    pub async fn load(name: &str, _asks: impl Future<Output = ()>) -> anyhow::Result<Option<Vec<u8>>> {
        let mut c = null_mut();
        // SAFETY: a name that ends, and a place for the answer, which is
        // copied and given back.
        unsafe {
            if CredReadW(target(name).as_ptr(), CRED_TYPE_GENERIC, 0, &mut c) == 0 {
                let e = io::Error::last_os_error();
                return if e.raw_os_error() == Some(ERROR_NOT_FOUND as i32) { Ok(None) } else { Err(e.into()) };
            }
            let (p, n) = ((*c).CredentialBlob, (*c).CredentialBlobSize as usize);
            let b = if n == 0 { vec![] } else { std::slice::from_raw_parts(p, n).to_vec() };
            CredFree(c.cast());
            Ok(Some(b))
        }
    }

    pub async fn save(name: &str, secret: &[u8]) -> anyhow::Result<()> {
        anyhow::ensure!(secret.len() <= CRED_MAX_CREDENTIAL_BLOB_SIZE as usize, "it's too long for the Credential Manager");
        let (mut t, mut who) = (target(name), wide("Teleshelf"));
        // SAFETY: a plain struct; all it points to lives longer than the call.
        let ok = unsafe {
            let mut c: CREDENTIALW = std::mem::zeroed();
            c.Type = CRED_TYPE_GENERIC;
            c.TargetName = t.as_mut_ptr();
            c.UserName = who.as_mut_ptr();
            c.CredentialBlob = secret.as_ptr().cast_mut();
            c.CredentialBlobSize = secret.len() as u32;
            // On this computer only.
            c.Persist = CRED_PERSIST_LOCAL_MACHINE;
            CredWriteW(&c, 0)
        };
        if ok == 0 {
            return Err(io::Error::last_os_error().into());
        }
        anyhow::ensure!(load(name, async {}).await?.as_deref() == Some(secret), "the password store didn't keep it");
        Ok(())
    }

    pub async fn remove(name: &str) -> anyhow::Result<()> {
        // SAFETY: a name that ends.
        if unsafe { CredDeleteW(target(name).as_ptr(), CRED_TYPE_GENERIC, 0) } == 0 {
            let e = io::Error::last_os_error();
            anyhow::ensure!(e.raw_os_error() == Some(ERROR_NOT_FOUND as i32), e);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A name of its own, so that tests don't meet.
    fn mark() -> String {
        format!("test-{}", crate::model::Id::new().hex())
    }

    #[test]
    fn the_menu_comes_and_goes() {
        let at = format!("Software\\Teleshelf-{}", mark());
        write_menu(&at, "C:\\my apps\\teleshelf.exe".as_ref(), true);
        let get = |p: &str, n: &str| Key::get(&format!("{at}\\{p}"), n);
        assert_eq!(get("Directory\\shell\\Teleshelf.Sync\\command", "").as_deref(), Some("\"C:\\my apps\\teleshelf.exe\" --sync \"%1\""));
        assert_eq!(get("*\\shell\\Teleshelf.Once\\command", "").as_deref(), Some("\"C:\\my apps\\teleshelf.exe\" \"%1\""));
        assert_eq!(get("*\\shell\\Teleshelf.Once", "").as_deref(), Some(crate::home::ONCE));
        // Files can't be kept synced, only folders.
        assert_eq!(get("*\\shell\\Teleshelf.Sync", ""), None);
        write_menu(&at, "C:\\my apps\\teleshelf.exe".as_ref(), false);
        assert_eq!(get("*\\shell\\Teleshelf.Once", ""), None);
        Key::drop_tree(&at);
    }

    #[tokio::test]
    async fn secrets_are_kept_and_forgotten() {
        let name = mark();
        assert_eq!(store::load(&name, async {}).await.unwrap(), None);
        store::remove(&name).await.unwrap();
        for s in [&b"{\"a\":\"\xc3\xa9\"}"[..], &[7; 2560]] {
            store::save(&name, s).await.unwrap();
            assert_eq!(store::load(&name, async {}).await.unwrap().as_deref(), Some(s));
        }
        assert!(store::save(&name, &[7; 2561]).await.is_err());
        store::remove(&name).await.unwrap();
        assert_eq!(store::load(&name, async {}).await.unwrap(), None);
    }

    #[test]
    fn odd_names_come_back() {
        let p = PathBuf::from(OsString::from_wide(&[b'C' as u16, b':' as u16, b'\\' as u16, 0xd800, b'x' as u16]));
        let b = bytes_of(&p);
        assert!(b[0] == 0xff && !b.contains(&0));
        assert_eq!(path_of(b), p);
    }

    #[test]
    fn real_paths_are_plain() {
        let d = crate::test_dir();
        let deep = (0..12).fold(d.path().to_path_buf(), |p, n| p.join(format!("a folder with a long name {n}")));
        std::fs::create_dir_all(&deep).unwrap();
        let r = real(&deep).unwrap();
        assert!(!r.to_string_lossy().starts_with("\\\\?") && r.is_dir() && r.ends_with("a folder with a long name 11"), "{r:?}");
        assert!(free_at(&deep).unwrap() > 0);
        let f = deep.join("f");
        std::fs::write(&f, vec![1; 100_000]).unwrap();
        assert!(room(&f, &f.metadata().unwrap()) >= 65536);
    }

    #[test]
    fn programs_are_told_from_files() {
        for p in ["a.exe", "b.BAT", "c.lnk", "d.ps1", "e.js", "f.scr", "g.msi"] {
            assert!(runs(p.as_ref()), "{p}");
        }
        for p in ["a.pdf", "b.txt", "c.mkv", "d.docx", "e", "f.jpg", "g.zip"] {
            assert!(!runs(p.as_ref()), "{p}");
        }
    }
}
