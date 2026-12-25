//! With WinFsp, which the person installs once.

use crate::crypto::BLOCK_PLAIN;
use crate::engine::{Engine, ReadError, Work};
use crate::index::Index;
use crate::model::{Id, now};
use crate::os;
use parking_lot::Mutex;
use std::collections::HashMap;
use std::ffi::c_void;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use super::waits::Waits;
use winfsp_wrs::*;

unsafe extern "C" {
    /// Which program it is that opens something. Known only just then.
    fn FspFileSystemOperationProcessIdF() -> u32;
}

/// How long a program waits for a piece before it gets an error.
const PATIENCE: Duration = Duration::from_secs(90);
const PATIENCE_OFFLINE: Duration = Duration::from_secs(12);
/// The same once one has waited for nothing. Virus scanners look into a file
/// each time it's opened, and all of that would add up.
const PATIENCE_LOST: Duration = Duration::from_secs(1);

/// How long one read may gather.
const ENOUGH: Duration = Duration::from_secs(20);

/// What to say where it isn't installed.
pub const MISSING: &str = "The folder needs WinFsp, a small free program. Install it from winfsp.dev, then turn the folder on again.";

/// Whether there can be a folder at all.
pub fn there() -> bool {
    // To see how it is without.
    #[cfg(debug_assertions)]
    if std::env::var_os("TELESHELF_NO_WINFSP").is_some() {
        return false;
    }
    init().is_ok()
}

/// Where our own folders are shown just now. What's in there is on the shelf
/// already.
static SHOWN: Mutex<Vec<PathBuf>> = Mutex::new(vec![]);
pub fn shown() -> Vec<PathBuf> {
    SHOWN.lock().clone()
}

pub struct Mount {
    fs: Option<FileSystem>,
    at: PathBuf,
    shut: Arc<AtomicBool>,
    used: Arc<AtomicU64>,
    over: Arc<AtomicBool>,
    waits: Arc<Waits>,
}

impl Mount {
    /// Shows the shelf at `at`. If there's something in that folder already,
    /// it's moved aside; the second value says where to.
    pub fn new(engine: Arc<Engine>, at: &Path) -> io::Result<(Mount, Option<PathBuf>)> {
        if !there() {
            return Err(io::Error::other(MISSING));
        }
        // Windows makes the folder itself, and takes it away again, even after
        // a crash. Until then there must be none, so while Teleshelf isn't
        // running, nobody can save something there that goes nowhere.
        let mut aside = None;
        if std::fs::symlink_metadata(at).is_ok() && std::fs::remove_dir(at).is_err() {
            let base = at.file_name().unwrap_or_default().to_string_lossy().into_owned();
            let to = (1..).map(|n| at.with_file_name(if n == 1 { format!("{base} (found here)") } else { format!("{base} (found here {n})") })).find(|p| !p.exists()).expect("there are enough numbers");
            std::fs::rename(at, &to)?;
            aside = Some(to);
        }
        if let Some(p) = at.parent() {
            std::fs::create_dir_all(p)?;
        }
        let shut = Arc::new(AtomicBool::new(false));
        let used = Arc::new(AtomicU64::new(0));
        let sd = SecurityDescriptor::from_wstr(&U16CString::from_str_truncate(os::only_me()?)).map_err(io::Error::other)?;
        let waits = Waits::new(&engine, tokio::runtime::Handle::current());
        let inner = Arc::new(Inner { waits: waits.clone(), e: engine, shut: shut.clone(), used: used.clone(), rt: tokio::runtime::Handle::current(), open: Default::default(), next: AtomicU64::new(1), listed: Default::default(), sd, began: now(), lost: AtomicBool::new(false) });
        let mut p = Params::default();
        let v = &mut p.volume_params;
        v.set_sector_size(4096).set_sectors_per_allocation_unit(1).set_max_component_length(255);
        v.set_volume_creation_time(filetime(now())).set_volume_serial_number(0x7E1E_5E1F);
        // How long Windows may rely on what it was told.
        v.set_file_info_timeout(1000);
        // Longer than anything takes here. Should Teleshelf be killed, whoever
        // waits for it is let go after that.
        v.set_irp_timeout(150_000);
        v.set_case_sensitive_search(false).set_case_preserved_names(true).set_unicode_on_disk(true);
        v.set_persistent_acls(false).set_post_cleanup_when_modified_only(true).set_allow_open_in_kernel_mode(true);
        let _ = v.set_file_system_name(u16cstr!("Teleshelf"));
        let place = U16CString::from_os_str(at.to_string_lossy().replace('/', "\\")).map_err(io::Error::other)?;
        let fs = FileSystem::start(p, Some(&place), Fs(inner.clone())).map_err(|e| io::Error::other(format!("Windows couldn't make the folder {} (0x{e:08X}).", at.display())))?;
        SHOWN.lock().push(at.into());
        let over = Arc::new(AtomicBool::new(false));
        inner.watch(at.into(), over.clone());
        Ok((Mount { fs: Some(fs), at: at.into(), shut, used, over, waits }, aside))
    }

    /// Nothing stays behind that would have to be taken away.
    pub fn forget(_: &Path) {}

    /// While the passcode is asked for, nothing in the folder can be listed or
    /// opened. Programs that have a file open already can finish, so that
    /// nothing half saved is lost.
    pub fn shut(&self, on: bool) {
        self.shut.store(on, Relaxed);
        os::folder_changed(&self.at);
    }

    /// When a program last opened or saved something in it.
    pub fn used(&self) -> SystemTime {
        UNIX_EPOCH + Duration::from_millis(self.used.load(Relaxed))
    }

    pub fn at(&self) -> &Path {
        &self.at
    }

    /// Where a file is in it.
    pub fn path_of(&self, ix: &Index, id: Id) -> PathBuf {
        self.at.join(ix.windows_path(id))
    }
    /// And what's at a place in it.
    pub fn find(&self, ix: &Index, p: &Path) -> Option<Id> {
        ix.windows_find(p.strip_prefix(&self.at).ok()?)
    }

    pub fn is_alive(&self) -> bool {
        self.fs.is_some() && self.at.symlink_metadata().is_ok()
    }
}

impl Drop for Mount {
    fn drop(&mut self) {
        self.over.store(true, Relaxed);
        self.waits.close();
        if let Some(fs) = self.fs.take() {
            // Waits for programs that are reading.
            fs.stop();
        }
        let mut l = SHOWN.lock();
        if let Some(n) = l.iter().position(|p| *p == self.at) {
            l.remove(n);
        }
    }
}

/// Counted in steps of 100 nanoseconds from 1601.
fn filetime(ms: i64) -> u64 {
    (ms.max(0) as u64) * 10_000 + 116_444_736_000_000_000
}
fn millis(t: u64) -> i64 {
    (t as i64 - 116_444_736_000_000_000) / 10_000
}

type Is<T> = Result<T, NTSTATUS>;

fn status(e: &ReadError) -> NTSTATUS {
    match e {
        ReadError::Offline => STATUS_IO_TIMEOUT,
        e => {
            eprintln!("teleshelf: a file couldn't be read: {e}");
            STATUS_IO_DEVICE_ERROR
        }
    }
}
fn trouble(e: io::Error) -> NTSTATUS {
    use io::ErrorKind::*;
    match e.kind() {
        StorageFull => STATUS_DISK_FULL,
        NotFound => STATUS_OBJECT_NAME_NOT_FOUND,
        AlreadyExists => STATUS_OBJECT_NAME_COLLISION,
        PermissionDenied => STATUS_ACCESS_DENIED,
        InvalidInput => STATUS_OBJECT_NAME_INVALID,
        _ => STATUS_IO_DEVICE_ERROR,
    }
}

/// What a program has open.
struct Handle {
    no: u64,
    /// The number of the program.
    who: u32,
    /// Changes if the file takes another one's place.
    id: Mutex<Id>,
    dir: bool,
    /// Set once something is written.
    work: Mutex<Option<Arc<Work>>>,
    /// Where the last read ended, and how many followed one another.
    last: AtomicU64,
    run: AtomicU64,
    /// What a listing that goes on later began with.
    list: Mutex<Option<Arc<Vec<(String, Id)>>>>,
}

impl Handle {
    fn id(&self) -> Id {
        *self.id.lock()
    }
}

/// Windows keeps it as a pointer. There's none if something is about the
/// whole disk.
struct Open(Option<Arc<Handle>>);

impl FileContextKind for Open {
    const MODE: FileContextMode = FileContextMode::Descriptor;

    unsafe fn write(self, out: *mut *mut c_void) {
        let p = self.0.map_or(std::ptr::null_mut(), |h| Arc::into_raw(h).cast_mut().cast());
        // SAFETY: the caller has a place for it.
        unsafe { out.write(p) }
    }
    unsafe fn access(raw: *mut c_void) -> Open {
        if raw.is_null() {
            return Open(None);
        }
        // SAFETY: it's from `write`, and not closed yet.
        unsafe {
            Arc::increment_strong_count(raw as *const Handle);
            Open(Some(Arc::from_raw(raw as *const Handle)))
        }
    }
    unsafe fn access_for_close(raw: *mut c_void) -> Open {
        // SAFETY: it's from `write`, and this is the last we hear of it.
        Open((!raw.is_null()).then(|| unsafe { Arc::from_raw(raw as *const Handle) }))
    }
}

struct Inner {
    e: Arc<Engine>,
    waits: Arc<Waits>,
    shut: Arc<AtomicBool>,
    used: Arc<AtomicU64>,
    rt: tokio::runtime::Handle,
    open: Mutex<HashMap<u64, Weak<Handle>>>,
    next: AtomicU64,
    /// Folders that were listed lately, and what they showed then.
    listed: Mutex<HashMap<Id, (Instant, u64)>>,
    sd: SecurityDescriptor,
    began: i64,
    /// Someone waited for the connection, and it didn't come back since.
    lost: AtomicBool,
}

struct Fs(Arc<Inner>);

impl Inner {
    fn open_now(&self) -> Is<()> {
        if self.shut.load(Relaxed) { Err(STATUS_ACCESS_DENIED) } else { Ok(()) }
    }

    fn patience(&self) -> Duration {
        if !self.e.remote.status().borrow().offline {
            self.lost.store(false, Relaxed);
            return PATIENCE;
        }
        if self.lost.load(Relaxed) { PATIENCE_LOST } else { PATIENCE_OFFLINE }
    }
    fn status(&self, e: ReadError) -> NTSTATUS {
        if matches!(e, ReadError::Offline) {
            self.lost.store(true, Relaxed);
        }
        status(&e)
    }

    /// What's at a path, which always begins with a backslash.
    fn find(&self, path: &U16CStr) -> Is<Id> {
        let p = path.to_string().map_err(|_| STATUS_OBJECT_NAME_NOT_FOUND)?;
        self.e.look(|ix| {
            let mut parts = p.split('\\').filter(|n| !n.is_empty()).peekable();
            let mut at = Id::ROOT;
            while let Some(n) = parts.next() {
                let missing = if parts.peek().is_some() { STATUS_OBJECT_PATH_NOT_FOUND } else { STATUS_OBJECT_NAME_NOT_FOUND };
                if !ix.is_dir(at) {
                    return Err(STATUS_OBJECT_PATH_NOT_FOUND);
                }
                at = ix.windows_child(at, n).ok_or(missing)?;
            }
            Ok(at)
        })
    }

    /// The folder something is to be in, and its name there.
    fn place(&self, path: &U16CStr) -> Is<(Id, String)> {
        let p = path.to_string().map_err(|_| STATUS_OBJECT_NAME_INVALID)?;
        let (dir, name) = p.rsplit_once('\\').ok_or(STATUS_OBJECT_NAME_INVALID)?;
        if name.is_empty() {
            return Err(STATUS_OBJECT_NAME_COLLISION);
        }
        let dir = self.find(&U16CString::from_str_truncate(dir)).map_err(|_| STATUS_OBJECT_PATH_NOT_FOUND)?;
        if self.e.look(|ix| ix.is_dir(dir)) { Ok((dir, name.into())) } else { Err(STATUS_OBJECT_PATH_NOT_FOUND) }
    }

    fn info(&self, id: Id) -> Is<FileInfo> {
        let (dir, at, added) = if id == Id::ROOT { (true, self.began, self.began) } else { self.e.look(|ix| ix.get(id).map(|i| (i.is_dir(), i.modified, i.added))).ok_or(STATUS_OBJECT_NAME_NOT_FOUND)? };
        let size = if dir { 0 } else { self.e.size(id) };
        let kind = if dir {
            FileAttributes::DIRECTORY
        } else if self.e.is_here(id) {
            FileAttributes::ARCHIVE
        } else {
            // Explorer doesn't fetch those only to make a preview, and Windows
            // Search leaves them alone.
            FileAttributes::ARCHIVE | FileAttributes::OFFLINE
        };
        let mut i = FileInfo::default();
        i.set_file_attributes(kind).set_file_size(size).set_allocation_size(size.div_ceil(4096) * 4096);
        i.set_time(filetime(at)).set_creation_time(filetime(added.min(at.max(1))));
        i.set_index_number(u64::from_le_bytes(id.0[..8].try_into().expect("eight")));
        Ok(i)
    }

    fn keep(&self, id: Id, dir: bool, work: Option<Arc<Work>>) -> Arc<Handle> {
        if !dir {
            self.used.store(now() as u64, Relaxed);
        }
        let no = self.next.fetch_add(1, Relaxed);
        // SAFETY: only asks; this is called while something is opened.
        let who = unsafe { FspFileSystemOperationProcessIdF() };
        let h = Arc::new(Handle { no, who, id: Mutex::new(id), dir, work: Mutex::new(work), last: AtomicU64::new(0), run: AtomicU64::new(0), list: Default::default() });
        self.open.lock().insert(no, Arc::downgrade(&h));
        h
    }

    /// The working copy of an open file, made on first use.
    fn work(&self, h: &Handle, empty: bool) -> Is<Arc<Work>> {
        if h.dir {
            return Err(STATUS_FILE_IS_A_DIRECTORY);
        }
        let mut w = h.work.lock();
        if let Some(w) = &*w {
            if empty {
                w.set_len(0).map_err(trouble)?;
            }
            return Ok(w.clone());
        }
        let n = self.rt.block_on(self.e.open_work(h.id(), empty, self.patience())).map_err(|e| self.status(e))?;
        *w = Some(n.clone());
        Ok(n)
    }

    /// Lets go of the working copy.
    fn done(&self, h: &Handle) {
        if h.work.lock().take().is_some() {
            self.e.close_work(h.id());
        }
    }

    fn rename(&self, id: Id, new: &U16CStr, replace: bool) -> Is<()> {
        self.open_now()?;
        if id == Id::ROOT {
            return Err(STATUS_ACCESS_DENIED);
        }
        let (to, name) = self.place(new)?;
        let (dir, there, name) = self.e.look(|ix| {
            // Only moved: it keeps the name it can't show here.
            let same = ix.windows_name(id).is_some_and(|n| n == name);
            let name = ix.get(id).filter(|i| same && i.parent != to).map_or(name.clone(), |i| i.name.clone());
            (ix.is_dir(id), ix.windows_child(to, new.to_string_lossy().rsplit('\\').next().unwrap_or_default()).filter(|t| *t != id).map(|t| (t, ix.is_dir(t))), name)
        });
        if let Some((over, over_dir)) = there {
            if !replace {
                return Err(STATUS_OBJECT_NAME_COLLISION);
            }
            if dir || over_dir {
                return Err(STATUS_ACCESS_DENIED);
            }
            if !self.e.replace(id, over) {
                return Err(STATUS_IO_DEVICE_ERROR);
            }
            // The program goes on with the moved file, while for us the old
            // file got new content.
            if self.e.look(|ix| ix.get(id).is_none()) {
                for h in self.open.lock().values().filter_map(Weak::upgrade) {
                    let mut i = h.id.lock();
                    if *i == id {
                        *i = over;
                    }
                }
            }
            return Ok(());
        }
        if self.e.move_as(id, to, &name) { Ok(()) } else { Err(STATUS_INVALID_PARAMETER) }
    }

    /// A number for what a folder shows.
    fn looks(&self, dir: Id) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut h = std::hash::DefaultHasher::new();
        let l = self.e.look(|ix| ix.windows_names(dir).iter().filter_map(|(n, id)| Some((n.clone(), *id, ix.get(*id)?.modified))).collect::<Vec<_>>());
        for (n, id, at) in l {
            (n, at, self.e.size(id)).hash(&mut h);
        }
        h.finish()
    }

    /// Explorer only looks again if it's told to. What programs do in the
    /// folder it hears from Windows, but not what happens on the shelf.
    fn watch(self: &Arc<Self>, at: PathBuf, over: Arc<AtomicBool>) {
        let s = Arc::downgrade(self);
        std::thread::spawn(move || {
            let mut last = 0;
            while !over.load(Relaxed) {
                std::thread::sleep(Duration::from_secs(1));
                let Some(s) = s.upgrade() else { return };
                let n = s.e.changes();
                if n == last || over.load(Relaxed) {
                    continue;
                }
                last = n;
                s.listed.lock().retain(|_, l| l.0.elapsed() < Duration::from_secs(1800));
                let all: Vec<(Id, u64)> = s.listed.lock().iter().map(|(id, l)| (*id, l.1)).collect();
                for (id, was) in all {
                    let is = s.looks(id);
                    if is != was {
                        if let Some(l) = s.listed.lock().get_mut(&id) {
                            l.1 = is;
                        }
                        os::folder_changed(&at.join(s.e.look(|ix| ix.windows_path(id))));
                    }
                }
            }
        });
    }
}

/// Nothing here works on the whole disk.
fn one(o: Open) -> Is<Arc<Handle>> {
    o.0.ok_or(STATUS_INVALID_DEVICE_REQUEST)
}

impl FileSystemInterface for Fs {
    type FileContext = Open;

    const GET_VOLUME_INFO_DEFINED: bool = true;
    const GET_SECURITY_BY_NAME_DEFINED: bool = true;
    const CREATE_DEFINED: bool = true;
    const OPEN_DEFINED: bool = true;
    const OVERWRITE_DEFINED: bool = true;
    const CLEANUP_DEFINED: bool = true;
    const CLOSE_DEFINED: bool = true;
    const READ_DEFINED: bool = true;
    const WRITE_DEFINED: bool = true;
    const FLUSH_DEFINED: bool = true;
    const GET_FILE_INFO_DEFINED: bool = true;
    const SET_BASIC_INFO_DEFINED: bool = true;
    const SET_FILE_SIZE_DEFINED: bool = true;
    const CAN_DELETE_DEFINED: bool = true;
    const RENAME_DEFINED: bool = true;
    const GET_SECURITY_DEFINED: bool = true;
    const SET_SECURITY_DEFINED: bool = true;
    const READ_DIRECTORY_DEFINED: bool = true;

    fn get_volume_info(&self) -> Is<VolumeInfo> {
        // What's copied in has to fit on this computer until it's up, so its
        // free space is what counts.
        let free = self.0.e.disk_free();
        VolumeInfo::new(self.0.e.used() + free, free, u16str!("Teleshelf")).map_err(|_| STATUS_INVALID_PARAMETER)
    }

    fn get_security_by_name(&self, path: &U16CStr, _: impl Fn() -> Option<FileAttributes>) -> Is<(FileAttributes, PSecurityDescriptor, bool)> {
        self.0.open_now()?;
        let id = self.0.find(path)?;
        let dir = self.0.e.look(|ix| ix.is_dir(id));
        Ok((if dir { FileAttributes::DIRECTORY } else { FileAttributes::ARCHIVE }, self.0.sd.as_ptr(), false))
    }

    fn create(&self, path: &U16CStr, how: CreateFileInfo, _: SecurityDescriptor) -> Is<(Open, FileInfo)> {
        let s = &self.0;
        s.open_now()?;
        let (to, name) = s.place(path)?;
        if s.e.look(|ix| ix.windows_child(to, &name).is_some()) {
            return Err(STATUS_OBJECT_NAME_COLLISION);
        }
        let h = if how.create_options.is(CreateOptions::FILE_DIRECTORY_FILE) {
            s.keep(s.e.new_folder(to, &name).ok_or(STATUS_OBJECT_NAME_INVALID)?, true, None)
        } else {
            let (id, w) = s.e.create(to, &name).map_err(trouble)?;
            s.keep(id, false, Some(w))
        };
        let i = s.info(h.id())?;
        Ok((Open(Some(h)), i))
    }

    fn open(&self, path: &U16CStr, _: CreateOptions, _: FileAccessRights) -> Is<(Open, FileInfo)> {
        let s = &self.0;
        s.open_now()?;
        let id = s.find(path)?;
        let i = s.info(id)?;
        Ok((Open(Some(s.keep(id, s.e.look(|ix| ix.is_dir(id)), None))), i))
    }

    fn overwrite(&self, o: Open, _: FileAttributes, _: bool, _: u64) -> Is<FileInfo> {
        let h = one(o)?;
        self.0.work(&h, true)?;
        self.0.e.set_modified(h.id(), now());
        self.0.info(h.id())
    }

    fn cleanup(&self, o: Open, _: Option<&U16CStr>, flags: CleanupFlags) {
        let Ok(h) = one(o) else { return };
        let id = h.id();
        if id == Id::ROOT {
            return;
        }
        if flags.is(CleanupFlags::DELETE) {
            if !h.dir {
                self.0.e.remove_file(id);
            } else if self.0.e.look(|ix| ix.child_count(id)) == 0 {
                // A folder that's opened to be deleted once it's closed comes
                // here without `can_delete` being asked. With something in
                // it, it has to stay.
                self.0.e.remove_folder(id);
            }
        } else if !h.dir && flags.is(CleanupFlags::SET_LAST_WRITE_TIME) {
            self.0.e.set_modified(id, now());
        }
        // The program is done with it, and may do something with the file at
        // once. `close` comes when Windows finds the time. Should anything be
        // written until then, it's opened again.
        self.0.done(&h);
    }

    fn close(&self, o: Open) {
        let Ok(h) = one(o) else { return };
        self.0.open.lock().remove(&h.no);
        self.0.done(&h);
    }

    fn read(&self, o: Open, to: &mut [u8], offset: u64) -> Is<usize> {
        let (s, h) = (&self.0, one(o)?);
        if h.dir {
            return Err(STATUS_FILE_IS_A_DIRECTORY);
        }
        let id = h.id();
        let size = s.e.size(id);
        if offset >= size {
            return if to.is_empty() { Ok(0) } else { Err(STATUS_END_OF_FILE) };
        }
        let end = offset + to.len() as u64;
        // Several may ask at once, not always in order.
        let near = offset.abs_diff(h.last.swap(end, Relaxed)) <= 4 << 20;
        let run = if near { h.run.fetch_add(1, Relaxed) + 1 } else { h.run.swap(0, Relaxed).min(0) };
        if run >= 2 {
            s.e.ahead(id, end / BLOCK_PLAIN as u64, run.clamp(3, 12));
        }
        // Some ask for all of a large file at once. On a slow line that takes
        // longer than Windows waits, so after a while they get what's here:
        // everybody asks again for the rest.
        let began = Instant::now();
        let mut n = 0;
        while n < to.len() && (n == 0 || began.elapsed() < ENOUGH) {
            let some = (to.len() - n).min(4 * BLOCK_PLAIN);
            let wait = s.patience();
            let at = offset + n as u64;
            let waiting = (!s.e.holds(id, at, some)).then(|| s.waits.begin(h.who, id));
            let r = s.rt.block_on(async {
                let stopped = async {
                    match &waiting {
                        Some(w) => w.stopped().await,
                        None => std::future::pending().await,
                    }
                };
                tokio::select! {
                    biased;
                    _ = stopped => None,
                    // Whoever asked for the same before may be more patient.
                    r = tokio::time::timeout(wait + Duration::from_secs(1), s.e.read(id, at, some, wait)) => Some(r.unwrap_or(Err(ReadError::Offline))),
                }
            });
            let Some(r) = r else {
                if n == 0 {
                    return Err(STATUS_CANCELLED);
                }
                break;
            };
            match r {
                Ok(b) if b.is_empty() => break,
                Ok(b) => {
                    let k = b.len().min(some);
                    to[n..n + k].copy_from_slice(&b[..k]);
                    n += k;
                }
                Err(e) if n == 0 => return Err(s.status(e)),
                Err(_) => break,
            }
        }
        if n == 0 && !to.is_empty() { Err(STATUS_END_OF_FILE) } else { Ok(n) }
    }

    fn write(&self, o: Open, b: &[u8], mode: WriteMode) -> Is<(usize, FileInfo)> {
        let (s, h) = (&self.0, one(o)?);
        s.used.store(now() as u64, Relaxed);
        let w = s.work(&h, false)?;
        let (at, b) = match mode {
            WriteMode::Normal { offset } => (offset, b),
            WriteMode::WriteToEOF => (w.size(), b),
            // The file mustn't grow.
            WriteMode::ConstrainedIO { offset } => (offset, &b[..w.size().saturating_sub(offset).min(b.len() as u64) as usize]),
        };
        if !b.is_empty() {
            Work::write(&w, at, b).map_err(trouble)?;
        }
        Ok((b.len(), s.info(h.id())?))
    }

    fn flush(&self, o: Open) -> Is<FileInfo> {
        // Everything at once: each program can do that for itself.
        let Open(Some(h)) = o else { return Ok(FileInfo::default()) };
        let w = h.work.lock().clone();
        if let Some(w) = w {
            w.sync().map_err(trouble)?;
        }
        self.0.info(h.id())
    }

    fn get_file_info(&self, o: Open) -> Is<FileInfo> {
        self.0.info(one(o)?.id())
    }

    fn set_basic_info(&self, o: Open, _: FileAttributes, _: u64, _: u64, written: u64, _: u64) -> Is<FileInfo> {
        let h = one(o)?;
        if written != 0 && h.id() != Id::ROOT {
            self.0.e.set_modified(h.id(), millis(written));
        }
        self.0.info(h.id())
    }

    fn set_file_size(&self, o: Open, size: u64, room: bool) -> Is<FileInfo> {
        let (s, h) = (&self.0, one(o)?);
        if h.dir {
            return Err(STATUS_FILE_IS_A_DIRECTORY);
        }
        // Room set aside changes nothing, unless there's less of it.
        if !room || size < s.e.size(h.id()) {
            s.work(&h, size == 0)?.set_len(size).map_err(trouble)?;
        }
        s.info(h.id())
    }

    fn can_delete(&self, o: Open, _: &U16CStr) -> Is<()> {
        let h = one(o)?;
        self.0.open_now()?;
        if h.id() == Id::ROOT {
            return Err(STATUS_ACCESS_DENIED);
        }
        if h.dir && self.0.e.look(|ix| ix.child_count(h.id())) > 0 { Err(STATUS_DIRECTORY_NOT_EMPTY) } else { Ok(()) }
    }

    fn rename(&self, o: Open, _: &U16CStr, new: &U16CStr, replace: bool) -> Is<()> {
        self.0.rename(one(o)?.id(), new, replace)
    }

    fn get_security(&self, _: Open) -> Is<PSecurityDescriptor> {
        Ok(self.0.sd.as_ptr())
    }
    /// It's this person's alone, whatever a program would like. Saying no
    /// makes some give up on copying the file.
    fn set_security(&self, _: Open, _: u32, _: PSecurityDescriptor) -> Is<()> {
        Ok(())
    }

    fn read_directory(&self, o: Open, after: Option<&U16CStr>, mut add: impl FnMut(DirInfo) -> bool) -> Is<()> {
        let (s, h) = (&self.0, one(o)?);
        if !h.dir {
            return Err(STATUS_NOT_A_DIRECTORY);
        }
        let id = h.id();
        if after.is_none() {
            s.open_now()?;
            *h.list.lock() = Some(s.e.look(|ix| ix.windows_names(id)));
            let looks = s.looks(id);
            s.listed.lock().insert(id, (Instant::now(), looks));
        }
        // Windows may know the beginning from another program that asked a
        // moment ago, and only want the rest.
        let l = h.list.lock().get_or_insert_with(|| s.e.look(|ix| ix.windows_names(id))).clone();
        let after = after.map(|a| a.to_string_lossy());
        // These two come first, but not at the top.
        let up = s.e.look(|ix| ix.get(id).map(|i| i.parent));
        if let Some(up) = up {
            if after.is_none() && !add(DirInfo::from_str(s.info(id)?, ".")) {
                return Ok(());
            }
            if after.as_deref().is_none_or(|a| a == ".") && !add(DirInfo::from_str(s.info(up)?, "..")) {
                return Ok(());
            }
        }
        let from = match after.as_deref() {
            None | Some("." | "..") => 0,
            Some(a) => l.partition_point(|(n, _)| n.as_str() <= a),
        };
        for (n, id) in &l[from..] {
            // It may be gone since.
            if let Ok(i) = s.info(*id)
                && !add(DirInfo::from_str(i, n))
            {
                break;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::crypto::RecoveryKey;
    use crate::engine::Limits;
    use crate::fake::Fake;
    use crate::remote::Remote;
    use std::fs;
    use std::io::{Read, Seek, SeekFrom, Write};

    struct Shelf {
        dir: tempfile::TempDir,
        fake: Arc<Fake>,
        e: Arc<Engine>,
        at: PathBuf,
    }

    fn shelf() -> Shelf {
        let dir = crate::test_dir();
        let fake = Fake::new(dir.path().join("channel"));
        let e = Engine::open(&dir.path().join("shelf"), &RecoveryKey::new_random(), Remote::Fake(fake.clone()), 1, Limits::default(), 3).unwrap();
        e.start();
        let at = dir.path().join("a folder");
        Shelf { dir, fake, e, at }
    }

    /// Runs with a real folder, as programs see it. It has to be there: a
    /// test that says yes without WinFsp would say nothing.
    async fn with(f: impl FnOnce(&Shelf, Mount) + Send + 'static) {
        let s = shelf();
        let rt = tokio::runtime::Handle::current();
        let e = s.e.clone();
        tokio::task::spawn_blocking(move || {
            let _rt = rt.enter();
            let (m, aside) = Mount::new(s.e.clone(), &s.at).expect("these tests need WinFsp");
            assert!(aside.is_none() && m.is_alive());
            f(&s, m);
            assert!(!s.at.exists(), "the folder goes with it");
            assert!(!shown().contains(&s.at));
        })
        .await
        .unwrap();
        e.stop(Duration::from_secs(5)).await;
    }

    fn until(what: &str, f: impl Fn() -> bool) {
        let began = Instant::now();
        while !f() {
            assert!(began.elapsed() < Duration::from_secs(40), "waited too long: {what}");
            std::thread::sleep(Duration::from_millis(20));
        }
    }
    fn names(p: &Path) -> Vec<String> {
        let mut l: Vec<String> = fs::read_dir(p).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
        l.sort();
        l
    }
    fn noise(n: usize) -> Vec<u8> {
        let mut x = 0x2545F4914F6CDD1Du64;
        (0..n)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                x as u8
            })
            .collect()
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_shut_folder_shows_nothing_but_lets_programs_finish() {
        with(|s, m| {
            let at = &s.at;
            assert_eq!(m.used(), UNIX_EPOCH);
            fs::write(at.join("a.txt"), "hello").unwrap();
            assert!(m.used().elapsed().unwrap() < Duration::from_secs(5));
            let mut open = fs::File::create(at.join("b.txt")).unwrap();
            open.write_all(b"one ").unwrap();
            m.shut(true);
            let no = |r: io::Result<()>| assert_eq!(r.unwrap_err().kind(), io::ErrorKind::PermissionDenied);
            no(fs::read_dir(at).map(|_| ()));
            no(fs::File::open(at.join("a.txt")).map(|_| ()));
            no(fs::write(at.join("c.txt"), "x"));
            no(fs::remove_file(at.join("a.txt")));
            no(fs::rename(at.join("a.txt"), at.join("d.txt")));
            open.write_all(b"two").unwrap();
            drop(open);
            m.shut(false);
            assert_eq!(fs::read_to_string(at.join("b.txt")).unwrap(), "one two");
            assert_eq!(fs::read_to_string(at.join("a.txt")).unwrap(), "hello");
            assert_eq!(names(at), ["a.txt", "b.txt"]);
        })
        .await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn files_go_up_and_come_back_through_the_folder() {
        with(|s, _m| {
            let (at, e) = (&s.at, &s.e);
            let bytes = noise(5 * BLOCK_PLAIN + 12_345);
            fs::create_dir_all(at.join("Films/مجلد")).unwrap();
            let p = at.join("Films/مجلد/نهاية.bin");
            fs::write(&p, &bytes).unwrap();
            assert_eq!(fs::read(&p).unwrap(), bytes);
            until("uploads", || e.transfers().is_empty() && e.look(|ix| ix.find("Films/مجلد/نهاية.bin").and_then(|i| ix.get(i)).is_some_and(|i| i.is_up())));
            // Now all of it has to come from the channel.
            let id = e.look(|ix| ix.find("Films/مجلد/نهاية.bin")).unwrap();
            e.free_space(&[id]);
            assert!(!e.is_here(id));
            use std::os::windows::fs::MetadataExt;
            std::thread::sleep(Duration::from_millis(1100));
            assert_eq!(fs::metadata(&p).unwrap().file_attributes() & 0x1000, 0x1000, "marked as being elsewhere");
            let mut f = fs::File::open(&p).unwrap();
            f.seek(SeekFrom::Start(2_000_000)).unwrap();
            let mut b = [0; 1000];
            f.read_exact(&mut b).unwrap();
            assert_eq!(b, bytes[2_000_000..2_001_000]);
            assert_eq!(fs::read(&p).unwrap(), bytes);
            assert_eq!(f.seek(SeekFrom::End(0)).unwrap(), bytes.len() as u64);
            assert_eq!(f.read(&mut b).unwrap(), 0);
            // Changed in the middle, made longer and cut.
            let mut f = fs::File::options().read(true).write(true).open(&p).unwrap();
            f.seek(SeekFrom::Start(700_000)).unwrap();
            f.write_all(b"changed").unwrap();
            f.set_len(800_000).unwrap();
            drop(f);
            fs::File::options().append(true).open(&p).unwrap().write_all(b"the end").unwrap();
            let mut want = bytes[..800_000].to_vec();
            want[700_000..700_007].copy_from_slice(b"changed");
            want.extend(b"the end");
            assert_eq!(fs::read(&p).unwrap(), want);
            assert_eq!(fs::metadata(&p).unwrap().len(), want.len() as u64);
        })
        .await;
    }

    /// The ways programs save, among them those that write a new file first
    /// and put it in the old one's place.
    #[tokio::test(flavor = "multi_thread")]
    async fn programs_can_save_the_way_they_like() {
        with(|s, _m| {
            let (at, e) = (&s.at, &s.e);
            let p = at.join("doc.txt");
            fs::write(&p, "one").unwrap();
            until("the first", || e.transfers().is_empty() && e.look(|ix| ix.find("doc.txt").and_then(|i| ix.get(i)).is_some_and(|i| i.is_up())));
            let id = e.look(|ix| ix.find("doc.txt")).unwrap();
            // Written over.
            fs::write(&p, "two").unwrap();
            assert_eq!(fs::read_to_string(&p).unwrap(), "two");
            // Another file takes its place, and it stays the same item.
            fs::write(at.join("doc.tmp"), "three").unwrap();
            fs::rename(at.join("doc.tmp"), &p).unwrap();
            assert_eq!(fs::read_to_string(&p).unwrap(), "three");
            assert_eq!(e.look(|ix| ix.find("doc.txt")), Some(id));
            // As Word and others do, with the old one kept for a moment.
            fs::write(at.join("new.tmp"), "four").unwrap();
            let w = |p: &Path| os::wide(p.to_string_lossy().replace('/', "\\"));
            let (a, b, c) = (w(&p), w(&at.join("new.tmp")), w(&at.join("old.tmp")));
            // SAFETY: paths that end.
            let ok = unsafe { windows_sys::Win32::Storage::FileSystem::ReplaceFileW(a.as_ptr(), b.as_ptr(), c.as_ptr(), 0, std::ptr::null(), std::ptr::null()) };
            assert!(ok != 0, "{}", io::Error::last_os_error());
            assert_eq!(fs::read_to_string(&p).unwrap(), "four");
            assert_eq!(fs::read_to_string(at.join("old.tmp")).unwrap(), "three");
            fs::remove_file(at.join("old.tmp")).unwrap();
            assert_eq!(names(at), ["doc.txt"]);
            let began = Instant::now();
            while !e.transfers().is_empty() {
                assert!(began.elapsed() < Duration::from_secs(20), "{:?}", e.transfers().iter().map(|t| format!("{:?} {:?} {} of {}", t.state, t.kind, t.done, t.size)).collect::<Vec<_>>());
                std::thread::sleep(Duration::from_millis(20));
            }
            e.free_space(&[e.look(|ix| ix.find("doc.txt")).unwrap()]);
            assert_eq!(fs::read_to_string(&p).unwrap(), "four");
        })
        .await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn folders_and_names_behave() {
        with(|s, m| {
            let (at, e) = (&s.at, &s.e);
            let kind = |r: io::Result<()>| r.unwrap_err().kind();
            fs::create_dir(at.join("One")).unwrap();
            assert_eq!(kind(fs::create_dir(at.join("ONE"))), io::ErrorKind::AlreadyExists);
            assert_eq!(kind(fs::write(at.join("nowhere/x"), "")), io::ErrorKind::NotFound);
            fs::write(at.join("one/File.TXT"), "x").unwrap();
            // Any case finds it, and the one it was given stays.
            assert_eq!(fs::read_to_string(at.join("ONE/file.txt")).unwrap(), "x");
            assert_eq!(names(&at.join("oNe")), ["File.TXT"]);
            assert_eq!(kind(fs::remove_dir(at.join("One"))), io::ErrorKind::DirectoryNotEmpty);
            // Only the case changes.
            fs::rename(at.join("One/file.txt"), at.join("One/file.txt")).unwrap();
            fs::rename(at.join("One/file.txt"), at.join("One/FILE.txt")).unwrap();
            assert_eq!(names(&at.join("One")), ["FILE.txt"]);
            fs::rename(at.join("One"), at.join("Two")).unwrap();
            assert_eq!(names(at), ["Two"]);
            // A folder can't go into itself.
            assert!(fs::rename(at.join("Two"), at.join("Two/Three")).is_err());
            // Two that are one to Windows, and one it can't have at all.
            let two = e.look(|ix| ix.find("Two")).unwrap();
            e.add_bytes(two, "file.TXT", b"the other").unwrap();
            e.add_bytes(two, "what? a:b\\c", b"odd").unwrap();
            let dir = at.join("Two");
            assert_eq!(names(&dir), ["FILE.txt", "file (2).TXT", "what_ a_b_c"]);
            assert_eq!(fs::read_to_string(dir.join("FILE (2).txt")).unwrap(), "the other");
            assert_eq!(fs::read_to_string(dir.join("what_ a_b_c")).unwrap(), "odd");
            let odd = e.look(|ix| ix.find("Two/what? a:b\\c")).unwrap();
            let p = e.look(|ix| m.path_of(ix, odd));
            assert_eq!((fs::read_to_string(&p).unwrap().as_str(), e.look(|ix| m.find(ix, &p))), ("odd", Some(odd)));
            // Moved, it keeps its true name; renamed, it gets the new one.
            fs::rename(&p, at.join("what_ a_b_c")).unwrap();
            assert_eq!(e.look(|ix| ix.path(odd)), "what? a:b\\c");
            fs::rename(at.join("what_ a_b_c"), at.join("fine")).unwrap();
            assert_eq!(e.look(|ix| ix.path(odd)), "fine");
            // When they were changed can be set.
            let t = UNIX_EPOCH + Duration::from_secs(1_500_000_000);
            fs::File::options().write(true).open(at.join("fine")).unwrap().set_modified(t).unwrap();
            assert_eq!(fs::metadata(at.join("fine")).unwrap().modified().unwrap(), t);
            // What's deleted is in the trash, as one thing.
            fs::remove_dir_all(&dir).unwrap();
            assert_eq!(names(at), ["fine"]);
        })
        .await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn large_folders_are_listed_whole() {
        with(|s, _m| {
            let id = s.e.new_folder(Id::ROOT, "many").unwrap();
            let mut want: Vec<String> = (0..1500).map(|n| format!("{} number {n}.txt", ["file", "ملف", "Datei with a rather long name so that few fit at once"][n % 3])).collect();
            for n in &want {
                s.e.new_folder(id, n).unwrap();
            }
            want.sort();
            assert_eq!(names(&s.at.join("many")), want);
        })
        .await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn many_programs_at_once_get_their_own() {
        with(|s, _m| {
            std::thread::scope(|t| {
                for n in 0..12u8 {
                    let at = &s.at;
                    t.spawn(move || {
                        for k in 0..6u8 {
                            let (p, q) = (at.join(format!("{n}-{k}.tmp")), at.join(format!("{n}.bin")));
                            let b = vec![n * 10 + k; 200_000 + n as usize];
                            fs::write(&p, &b).unwrap();
                            fs::rename(&p, &q).unwrap();
                            assert_eq!(fs::read(&q).unwrap(), b);
                        }
                    });
                }
            });
            assert_eq!(names(&s.at).len(), 12);
        })
        .await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_program_that_waits_can_be_let_go() {
        with(|s, m| {
            let (at, e) = (&s.at, &s.e);
            fs::write(at.join("a"), noise(6_000_000)).unwrap();
            until("uploads", || e.transfers().is_empty() && e.look(|ix| ix.find("a").and_then(|i| ix.get(i)).is_some_and(|i| i.is_up())));
            let id = e.look(|ix| ix.find("a")).unwrap();
            let me = std::process::id();
            // What's here already is no wait.
            assert_eq!(fs::read(at.join("a")).unwrap().len(), 6_000_000);
            assert!(m.waits.of(me).is_none());
            // Quick ones aren't worth a word.
            e.free_space(&[id]);
            assert_eq!(fs::read(at.join("a")).unwrap().len(), 6_000_000);
            assert!(m.waits.of(me).is_none_or(|w| !w.is_shown()));
            until("the end of it", || m.waits.of(me).is_none());

            // Twenty seconds' worth.
            e.free_space(&[id]);
            s.fake.speed.store(300_000, Relaxed);
            let p = at.join("a");
            let t = std::thread::spawn(move || (fs::read(p), Instant::now()));
            until("being shown", || m.waits.of(me).is_some_and(|w| w.is_shown()));
            assert!(!t.is_finished());
            let began = Instant::now();
            m.waits.of(me).unwrap().stop();
            let (r, at_last) = t.join().unwrap();
            assert!(r.is_err() && at_last - began < Duration::from_secs(2), "{r:?}");
            // It isn't fooled by trying again at once, but later it may.
            assert!(fs::read(at.join("a")).is_err());
            s.fake.speed.store(0, Relaxed);
            until("being forgotten", || m.waits.of(me).is_none());
            assert_eq!(fs::read(at.join("a")).unwrap().len(), 6_000_000);
        })
        .await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn without_a_connection_programs_hear_so() {
        with(|s, _m| {
            let (at, e) = (&s.at, &s.e);
            fs::write(at.join("a"), noise(2_000_000)).unwrap();
            until("uploads", || e.transfers().is_empty() && e.look(|ix| ix.find("a").and_then(|i| ix.get(i)).is_some_and(|i| i.is_up())));
            e.free_space(&[e.look(|ix| ix.find("a")).unwrap()]);
            s.fake.offline.store(true, Relaxed);
            s.fake.set_status(crate::tg::Status { offline: true, ..Default::default() });
            let began = Instant::now();
            assert!(fs::read(at.join("a")).is_err());
            assert!(fs::read(at.join("a")).is_err());
            assert!(began.elapsed() < PATIENCE_OFFLINE + Duration::from_secs(12), "{:?}", began.elapsed());
            // The rest still works.
            fs::write(at.join("b"), "x").unwrap();
            assert_eq!(names(at), ["a", "b"]);
            s.fake.offline.store(false, Relaxed);
            until("being online", || !e.remote.status().borrow().offline);
            assert_eq!(fs::read(at.join("a")).unwrap().len(), 2_000_000);
        })
        .await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn whats_there_already_is_moved_aside() {
        let s = shelf();
        fs::create_dir_all(s.at.join("mine")).unwrap();
        let (rt, e) = (tokio::runtime::Handle::current(), s.e.clone());
        tokio::task::spawn_blocking(move || {
            let _rt = rt.enter();
            // Turned on and off, as someone may do.
            for n in 0..3 {
                let (m, aside) = Mount::new(s.e.clone(), &s.at).unwrap();
                assert_eq!(aside, (n == 0).then(|| s.dir.path().join("a folder (found here)")));
                fs::write(s.at.join("x"), "y").unwrap();
                assert!(shown().contains(&s.at));
                drop(m);
                assert!(!s.at.exists());
            }
            assert!(s.dir.path().join("a folder (found here)/mine").is_dir());
        })
        .await
        .unwrap();
        e.stop(Duration::from_secs(5)).await;
    }

    /// What a program gets that looks for some names only, as `dir file*` does.
    fn look_for(p: &Path) -> Vec<String> {
        use windows_sys::Win32::Storage::FileSystem::{FindClose, FindFirstFileW, FindNextFileW, WIN32_FIND_DATAW};
        let mut l = vec![];
        // SAFETY: a path that ends, and a place for the answers.
        unsafe {
            let mut d: WIN32_FIND_DATAW = std::mem::zeroed();
            let h = FindFirstFileW(os::wide(format!("\\\\?\\{}", p.to_string_lossy().replace('/', "\\"))).as_ptr(), &mut d);
            if h == windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE {
                return l;
            }
            loop {
                let n = d.cFileName.iter().position(|c| *c == 0).unwrap_or(d.cFileName.len());
                l.push(String::from_utf16_lossy(&d.cFileName[..n]));
                if FindNextFileW(h, &mut d) == 0 {
                    break;
                }
            }
            FindClose(h);
        }
        l
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn programs_can_look_for_some_names_only() {
        with(|s, _m| {
            let at = s.at.join("some");
            fs::create_dir(&at).unwrap();
            for n in 1..=100 {
                fs::write(at.join(format!("file{n}")), "").unwrap();
            }
            for n in 1..=400 {
                fs::write(at.join(format!("fileABCDEFGHIJKLMNOPQRSTUVXWYZfile{n}")), "").unwrap();
            }
            for n in 1..=10 {
                fs::create_dir(at.join(format!("dir{n}"))).unwrap();
            }
            let count = |p: &str| {
                let mut l = look_for(&at.join(p));
                let n = l.len();
                l.sort();
                l.dedup();
                assert_eq!(l.len(), n, "{p}: some came twice");
                n
            };
            assert_eq!((count("*"), count("DIR*"), count("fileA*"), count("file*"), count("file7"), count("nothing*")), (512, 10, 400, 500, 1, 0));
            // Another program just listed it, so Windows knows the beginning.
            for _ in 0..2 {
                assert_eq!((names(&at).len(), count("fileA*")), (510, 400));
                let mut slow = fs::read_dir(&at).unwrap();
                slow.next().unwrap().unwrap();
                std::thread::sleep(Duration::from_millis(1100));
                assert_eq!((slow.count(), count("*")), (509, 512));
            }
            for len in [200, 254, 255] {
                let name: String = ('0'..='9').cycle().take(len).collect();
                fs::write(at.join(&name), "x").unwrap();
                assert_eq!(look_for(&at.join(&name)), [name.clone()], "{len} letters");
                assert_eq!(fs::read_to_string(at.join(&name)).unwrap(), "x");
            }
        })
        .await;
    }

    /// Programs can ask for something to be deleted as soon as they close it.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_folder_with_something_in_it_is_never_deleted() {
        use std::os::windows::fs::OpenOptionsExt;
        with(|s, _m| {
            const DELETE_ON_CLOSE: u32 = 0x0400_0000;
            const FOLDERS_TOO: u32 = 0x0200_0000;
            let open = |p: &Path, new: bool| fs::File::options().read(true).write(true).create_new(new).custom_flags(DELETE_ON_CLOSE | FOLDERS_TOO).open(p);
            let at = s.at.join("full");
            fs::create_dir_all(at.join("inner")).unwrap();
            fs::write(at.join("inner/keep.txt"), "precious").unwrap();
            drop(open(&at, false).unwrap());
            drop(open(&at.join("inner"), false).unwrap());
            assert_eq!(fs::read_to_string(at.join("inner/keep.txt")).unwrap(), "precious");
            // Found at once, however long the name and however new the folder.
            for (k, len) in [254, 255, 12, 254, 255].into_iter().enumerate() {
                let d = s.at.join(format!("new {k}"));
                fs::create_dir(&d).unwrap();
                let p = d.join(('0'..='9').cycle().take(len).collect::<String>());
                let f = open(&p, true).unwrap();
                assert_eq!(look_for(&p).len(), 1, "{len} letters");
                drop(f);
                fs::remove_dir(&d).unwrap();
            }
            // What's meant to go does, and is there until then.
            let p = at.join("brief.txt");
            let mut f = open(&p, true).unwrap();
            f.write_all(b"x").unwrap();
            assert_eq!((look_for(&p), names(&at)), (vec!["brief.txt".to_string()], vec!["brief.txt".to_string(), "inner".into()]));
            drop(f);
            assert_eq!((look_for(&p), names(&at)), (vec![], vec!["inner".to_string()]));
            drop(open(&at.join("inner/keep.txt"), false).unwrap());
            drop(open(&at.join("inner"), false).unwrap());
            assert!(names(&at).is_empty());
        })
        .await;
    }
}
