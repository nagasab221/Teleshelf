//! With FUSE.

use crate::crypto::BLOCK_PLAIN;
use crate::engine::{Engine, ReadError, Work};
use crate::index::Index;
use crate::model::{Id, now};
use fuser::*;
use parking_lot::Mutex;
use std::collections::HashMap;
use std::ffi::OsStr;
use std::fs::File;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// How long the kernel may rely on what it was told.
const TTL: Duration = Duration::from_secs(1);
/// How long a program waits for a piece before it gets an error.
const PATIENCE: Duration = Duration::from_secs(90);
const PATIENCE_OFFLINE: Duration = Duration::from_secs(12);

const NOTE: &str = "Start Teleshelf to see your files.txt";

/// Whether there can be a folder at all. If not, making it says why.
pub fn there() -> bool {
    true
}

pub struct Mount {
    session: Option<BackgroundSession>,
    at: std::path::PathBuf,
    shut: Arc<AtomicBool>,
    used: Arc<AtomicU64>,
}

impl Mount {
    /// Shows the shelf at `at`. If there's something in that folder already,
    /// it's moved aside; the second value says where to.
    pub fn new(engine: Arc<Engine>, at: &Path) -> io::Result<(Mount, Option<std::path::PathBuf>)> {
        // Left behind by a crash.
        if std::fs::metadata(at).is_err_and(|e| e.raw_os_error() == Some(libc::ENOTCONN)) {
            let _ = std::process::Command::new("fusermount3").args(["-u", "-z"]).arg(at).status();
        }
        std::fs::create_dir_all(at)?;
        // Mounting needs a folder that can be written to.
        writable(&File::open(at)?, true);
        let others = std::fs::read_dir(at)?.flatten().any(|e| e.file_name() != NOTE);
        let mut aside = None;
        if others {
            let base = at.file_name().unwrap_or_default().to_string_lossy().into_owned();
            let to = (1..).map(|n| at.with_file_name(if n == 1 { format!("{base} (found here)") } else { format!("{base} (found here {n})") })).find(|p| !p.exists()).expect("there are enough numbers");
            std::fs::rename(at, &to)?;
            std::fs::create_dir_all(at)?;
            let _ = std::fs::remove_file(to.join(NOTE));
            aside = Some(to);
        }
        let _ = std::fs::write(at.join(NOTE), "Your files show up here while Teleshelf is running.\nAnything you put here while it isn't stays on this computer only.\n");
        // The bare folder, not the shelf that covers it in a moment.
        let bare = File::open(at)?;
        let mut c = Config::default();
        c.mount_options = vec![MountOption::FSName("teleshelf".into()), MountOption::Subtype("teleshelf".into()), MountOption::AutoUnmount, MountOption::DefaultPermissions, MountOption::NoDev, MountOption::NoSuid, MountOption::NoAtime];
        c.n_threads = Some(4);
        c.clone_fd = true;
        // SAFETY: these can't fail.
        let (uid, gid) = unsafe { (libc::getuid(), libc::getgid()) };
        let shut = Arc::new(AtomicBool::new(false));
        let used = Arc::new(AtomicU64::new(0));
        let fs = Fs(Arc::new(Inner { e: engine, shut: shut.clone(), used: used.clone(), rt: tokio::runtime::Handle::current(), inos: Mutex::new(Inos { of: HashMap::from([(Id::ROOT, 1)]), ids: HashMap::from([(1, Id::ROOT)]), next: 2 }), handles: Default::default(), next: AtomicU64::new(1), uid, gid, began: SystemTime::now() }));
        let session = Some(spawn_mount(fs, at, &c)?);
        // While Teleshelf isn't running, saving here should fail, rather than
        // seem to work and go nowhere. Done now, it holds after a crash too.
        writable(&bare, false);
        Ok((Mount { session, at: at.into(), shut, used }, aside))
    }

    /// Takes the bare folder away, if there's nothing in it.
    pub fn forget(at: &Path) {
        if let Ok(d) = File::open(at) {
            writable(&d, true);
        }
        let _ = std::fs::remove_file(at.join(NOTE));
        let _ = std::fs::remove_dir(at);
    }

    /// While the passcode is asked for, nothing in the folder can be listed or
    /// opened. Programs that have a file open already can finish, so that
    /// nothing half saved is lost.
    pub fn shut(&self, on: bool) {
        self.shut.store(on, Relaxed);
    }

    /// When a program last opened or saved something in it.
    pub fn used(&self) -> SystemTime {
        time(self.used.load(Relaxed) as i64)
    }

    pub fn at(&self) -> &Path {
        &self.at
    }

    /// Where a file is in it.
    pub fn path_of(&self, ix: &Index, id: Id) -> PathBuf {
        self.at.join(ix.path(id))
    }
    /// And what's at a place in it.
    pub fn find(&self, ix: &Index, p: &Path) -> Option<Id> {
        ix.find(p.strip_prefix(&self.at).ok()?.to_str()?)
    }

    pub fn is_alive(&self) -> bool {
        use std::os::unix::fs::MetadataExt;
        let dev = |p: Option<&Path>| p.and_then(|p| std::fs::metadata(p).ok()).map(|m| m.dev());
        self.session.is_some() && dev(Some(&self.at)).is_some_and(|d| Some(d) != dev(self.at.parent()))
    }
}

/// Where our own folder is shown. What's in there is on the shelf already.
pub fn shown() -> Vec<PathBuf> {
    let s = std::fs::read_to_string("/proc/self/mounts").unwrap_or_default();
    s.lines().filter(|l| l.contains(" fuse.teleshelf ")).filter_map(|l| l.split(' ').nth(1)).map(|p| PathBuf::from(p.replace("\\040", " ").replace("\\011", "\t").replace("\\012", "\n").replace("\\134", "\\"))).collect()
}

fn writable(dir: &File, on: bool) {
    use std::os::unix::fs::PermissionsExt;
    let _ = dir.set_permissions(std::fs::Permissions::from_mode(if on { 0o755 } else { 0o555 }));
}

impl Drop for Mount {
    fn drop(&mut self) {
        if let Some(s) = self.session.take() {
            let _ = s.umount_and_join();
        }
    }
}

struct Inos {
    of: HashMap<Id, u64>,
    ids: HashMap<u64, Id>,
    next: u64,
}

struct Inner {
    e: Arc<Engine>,
    shut: Arc<AtomicBool>,
    used: Arc<AtomicU64>,
    rt: tokio::runtime::Handle,
    inos: Mutex<Inos>,
    handles: Mutex<HashMap<u64, Arc<Handle>>>,
    next: AtomicU64,
    uid: u32,
    gid: u32,
    began: SystemTime,
}

enum Handle {
    File {
        ino: u64,
        /// Set once something is written.
        work: tokio::sync::Mutex<Option<Arc<Work>>>,
        /// Where the last read ended, and how many followed one another.
        last: AtomicU64,
        run: AtomicU64,
        append: bool,
    },
    Dir(Vec<(u64, FileType, String)>),
}

struct Fs(Arc<Inner>);

fn time(ms: i64) -> SystemTime {
    UNIX_EPOCH + Duration::from_millis(ms.max(0) as u64)
}

fn errno(e: &ReadError) -> Errno {
    match e {
        ReadError::Offline => Errno::ETIMEDOUT,
        // Programs only hear "input/output error".
        e => {
            eprintln!("teleshelf: a file couldn't be read: {e}");
            Errno::EIO
        }
    }
}

impl Inner {
    fn ino(&self, id: Id) -> u64 {
        let i = &mut *self.inos.lock();
        *i.of.entry(id).or_insert_with(|| {
            i.next += 1;
            i.ids.insert(i.next, id);
            i.next
        })
    }
    fn open_now(&self) -> Result<(), Errno> {
        if self.shut.load(Relaxed) { Err(Errno::EACCES) } else { Ok(()) }
    }
    fn id(&self, ino: INodeNo) -> Result<Id, Errno> {
        self.inos.lock().ids.get(&ino.0).copied().ok_or(Errno::ENOENT)
    }
    fn handle(&self, fh: FileHandle) -> Result<Arc<Handle>, Errno> {
        self.handles.lock().get(&fh.0).cloned().ok_or(Errno::EBADF)
    }
    fn keep(&self, h: Handle) -> FileHandle {
        if matches!(h, Handle::File { .. }) {
            self.used.store(now() as u64, Relaxed);
        }
        let n = self.next.fetch_add(1, Relaxed);
        self.handles.lock().insert(n, Arc::new(h));
        FileHandle(n)
    }
    fn child(&self, parent: Id, name: &OsStr) -> Result<Id, Errno> {
        let name = name.to_str().ok_or(Errno::ENOENT)?;
        self.e.look(|ix| ix.child(parent, name).map(|i| i.id)).ok_or(Errno::ENOENT)
    }
    fn attr(&self, id: Id) -> Result<FileAttr, Errno> {
        let (dir, at, added) = if id == Id::ROOT { (true, self.began, self.began) } else { self.e.look(|ix| ix.get(id).map(|i| (i.is_dir(), time(i.modified), time(i.added)))).ok_or(Errno::ENOENT)? };
        let size = if dir { 0 } else { self.e.size(id) };
        Ok(FileAttr {
            ino: INodeNo(self.ino(id)),
            size,
            blocks: size.div_ceil(512),
            atime: at,
            mtime: at,
            ctime: at,
            crtime: added,
            kind: if dir { FileType::Directory } else { FileType::RegularFile },
            perm: if dir { 0o755 } else { 0o644 },
            nlink: 1,
            uid: self.uid,
            gid: self.gid,
            rdev: 0,
            blksize: 128 * 1024,
            flags: 0,
        })
    }
    fn patience(&self) -> Duration {
        if self.e.remote.status().borrow().offline { PATIENCE_OFFLINE } else { PATIENCE }
    }

    /// The working copy of an open file, made on first use.
    async fn work(&self, h: &Handle) -> Result<Arc<Work>, Errno> {
        let Handle::File { ino, work, .. } = h else { return Err(Errno::EISDIR) };
        let id = self.id(INodeNo(*ino))?;
        let mut w = work.lock().await;
        if let Some(w) = &*w {
            return Ok(w.clone());
        }
        let n = self.e.open_work(id, false, self.patience()).await.map_err(|e| errno(&e))?;
        *w = Some(n.clone());
        Ok(n)
    }

    async fn resize(&self, id: Id, h: Option<Arc<Handle>>, size: u64) -> Result<(), Errno> {
        if let Some(h) = h {
            return self.work(&h).await?.set_len(size).map_err(Errno::from);
        }
        let w = self.e.open_work(id, size == 0, self.patience()).await.map_err(|e| errno(&e))?;
        let r = w.set_len(size).map_err(Errno::from);
        self.e.close_work(id);
        r
    }

    fn rename(&self, from: Id, name: &OsStr, to: Id, new: &OsStr, flags: RenameFlags) -> Result<(), Errno> {
        let id = self.child(from, name)?;
        let new = new.to_str().ok_or(Errno::EINVAL)?;
        if flags.contains(RenameFlags::RENAME_EXCHANGE) {
            return Err(Errno::EINVAL);
        }
        let there = self.e.look(|ix| ix.child(to, new).map(|i| (i.id, i.is_dir(), ix.child_count(i.id))));
        if let Some((over, over_dir, inside)) = there
            && over != id
        {
            if flags.contains(RenameFlags::RENAME_NOREPLACE) {
                return Err(Errno::EEXIST);
            }
            match (self.e.look(|ix| ix.is_dir(id)), over_dir) {
                (true, false) => return Err(Errno::ENOTDIR),
                (false, true) => return Err(Errno::EISDIR),
                (true, true) if inside > 0 => return Err(Errno::ENOTEMPTY),
                (true, true) => self.e.purge(&[over]),
                (false, false) => {
                    if !self.e.replace(id, over) {
                        return Err(Errno::EIO);
                    }
                    // The kernel goes on with the moved file's number, while
                    // for us the old file got new content.
                    if self.e.look(|ix| ix.get(id).is_none()) {
                        let i = &mut *self.inos.lock();
                        if let Some(n) = i.of.remove(&id) {
                            i.ids.insert(n, over);
                            i.of.insert(over, n);
                        }
                    }
                    return Ok(());
                }
            }
        }
        if self.e.move_as(id, to, new) { Ok(()) } else { Err(Errno::EINVAL) }
    }
}

macro_rules! tri {
    ($reply:ident, $e:expr) => {
        match $e {
            Ok(v) => v,
            Err(e) => return $reply.error(e),
        }
    };
}

impl Filesystem for Fs {
    fn init(&mut self, _: &Request, c: &mut KernelConfig) -> io::Result<()> {
        let _ = c.set_max_readahead(1 << 20);
        let _ = c.set_max_write(1 << 20);
        let _ = c.set_max_background(64);
        let _ = c.add_capabilities(InitFlags::FUSE_PARALLEL_DIROPS);
        Ok(())
    }

    fn lookup(&self, _: &Request, parent: INodeNo, name: &OsStr, reply: ReplyEntry) {
        let s = &self.0;
        tri!(reply, s.open_now());
        let a = tri!(reply, s.id(parent).and_then(|p| s.child(p, name)).and_then(|id| s.attr(id)));
        reply.entry(&TTL, &a, Generation(0));
    }

    fn getattr(&self, _: &Request, ino: INodeNo, _: Option<FileHandle>, reply: ReplyAttr) {
        let s = &self.0;
        let a = tri!(reply, s.id(ino).and_then(|id| s.attr(id)));
        reply.attr(&TTL, &a);
    }

    fn setattr(&self, _: &Request, ino: INodeNo, c: SetAttr, fh: Option<FileHandle>, _: bool, reply: ReplyAttr) {
        let s = self.0.clone();
        if fh.is_none() {
            tri!(reply, s.open_now());
        }
        let id = tri!(reply, s.id(ino));
        let mtime = c.mtime.map(|t| match t {
            TimeOrNow::SpecificTime(t) => t.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64),
            TimeOrNow::Now => now(),
        });
        let h = fh.and_then(|f| s.handle(f).ok());
        s.rt.clone().spawn(async move {
            if let Some(size) = c.size {
                tri!(reply, s.resize(id, h, size).await);
                if mtime.is_none() {
                    s.e.set_modified(id, now());
                }
            }
            if let Some(t) = mtime
                && id != Id::ROOT
            {
                s.e.set_modified(id, t);
            }
            let a = tri!(reply, s.attr(id));
            reply.attr(&TTL, &a);
        });
    }

    fn mkdir(&self, _: &Request, parent: INodeNo, name: &OsStr, _: Mode, _: Mode, _: Owner, _: &[SecurityContext<'_>], reply: ReplyEntry) {
        let s = &self.0;
        tri!(reply, s.open_now());
        let p = tri!(reply, s.id(parent));
        let name = tri!(reply, name.to_str().ok_or(Errno::EINVAL));
        if s.e.look(|ix| ix.child(p, name).is_some()) {
            return reply.error(Errno::EEXIST);
        }
        let id = tri!(reply, s.e.new_folder(p, name).ok_or(Errno::EINVAL));
        let a = tri!(reply, s.attr(id));
        reply.entry(&TTL, &a, Generation(0));
    }

    fn unlink(&self, _: &Request, parent: INodeNo, name: &OsStr, reply: ReplyEmpty) {
        let s = &self.0;
        tri!(reply, s.open_now());
        let id = tri!(reply, s.id(parent).and_then(|p| s.child(p, name)));
        if s.e.look(|ix| ix.is_dir(id)) {
            return reply.error(Errno::EISDIR);
        }
        s.e.remove_file(id);
        reply.ok();
    }

    fn rmdir(&self, _: &Request, parent: INodeNo, name: &OsStr, reply: ReplyEmpty) {
        let s = &self.0;
        tri!(reply, s.open_now());
        let id = tri!(reply, s.id(parent).and_then(|p| s.child(p, name)));
        let (dir, n) = s.e.look(|ix| (ix.is_dir(id), ix.child_count(id)));
        match (dir, n) {
            (false, _) => return reply.error(Errno::ENOTDIR),
            (true, 0) => s.e.remove_folder(id),
            _ => return reply.error(Errno::ENOTEMPTY),
        }
        reply.ok();
    }

    fn rename(&self, _: &Request, parent: INodeNo, name: &OsStr, newparent: INodeNo, newname: &OsStr, flags: RenameFlags, _: Option<Owner>, reply: ReplyEmpty) {
        let s = &self.0;
        tri!(reply, s.open_now());
        let (a, b) = (tri!(reply, s.id(parent)), tri!(reply, s.id(newparent)));
        tri!(reply, s.rename(a, name, b, newname, flags));
        reply.ok();
    }

    fn open(&self, _: &Request, ino: INodeNo, flags: OpenFlags, _: bool, reply: ReplyOpen) {
        let s = &self.0;
        tri!(reply, s.open_now());
        let id = tri!(reply, s.id(ino));
        tri!(reply, s.attr(id));
        let fh = s.keep(Handle::File { ino: ino.0, work: Default::default(), last: AtomicU64::new(0), run: AtomicU64::new(0), append: flags.0 & libc::O_APPEND != 0 });
        reply.opened(fh, FopenFlags::empty());
    }

    fn create(&self, _: &Request, parent: INodeNo, name: &OsStr, _: Mode, _: Mode, flags: OpenFlags, _: bool, _: Owner, _: &[SecurityContext<'_>], reply: ReplyCreate) {
        let s = &self.0;
        tri!(reply, s.open_now());
        let p = tri!(reply, s.id(parent));
        let name = tri!(reply, name.to_str().ok_or(Errno::EINVAL));
        let (id, w) = tri!(reply, s.e.create(p, name).map_err(Errno::from));
        let a = tri!(reply, s.attr(id));
        let fh = s.keep(Handle::File { ino: a.ino.0, work: tokio::sync::Mutex::new(Some(w)), last: AtomicU64::new(0), run: AtomicU64::new(0), append: flags.0 & libc::O_APPEND != 0 });
        reply.created(&TTL, &a, Generation(0), fh, FopenFlags::empty());
    }

    fn read(&self, _: &Request, _: INodeNo, fh: FileHandle, offset: u64, size: u32, _: OpenFlags, _: Option<LockOwner>, reply: ReplyData) {
        let s = self.0.clone();
        let h = tri!(reply, s.handle(fh));
        s.rt.clone().spawn(async move {
            let Handle::File { ino, last, run, .. } = &*h else { return reply.error(Errno::EISDIR) };
            let id = tri!(reply, s.id(INodeNo(*ino)));
            let end = offset + size as u64;
            // The kernel asks for several at once, not always in order.
            let near = offset.abs_diff(last.swap(end, Relaxed)) <= 4 << 20;
            let run = if near { run.fetch_add(1, Relaxed) + 1 } else { run.swap(0, Relaxed).min(0) };
            if run >= 2 {
                s.e.ahead(id, end / BLOCK_PLAIN as u64, run.clamp(3, 12));
            }
            match s.e.read(id, offset, size as usize, s.patience()).await {
                Ok(b) => reply.data(&b),
                Err(e) => reply.error(errno(&e)),
            }
        });
    }

    fn write(&self, _: &Request, _: INodeNo, fh: FileHandle, offset: u64, data: &[u8], _: WriteFlags, _: OpenFlags, _: Option<LockOwner>, reply: ReplyWrite) {
        let s = self.0.clone();
        let h = tri!(reply, s.handle(fh));
        let Handle::File { work, append, .. } = &*h else { return reply.error(Errno::EISDIR) };
        s.used.store(now() as u64, Relaxed);
        let append = *append;
        if let Ok(g) = work.try_lock()
            && let Some(w) = &*g
        {
            let at = if append { w.size().max(offset) } else { offset };
            return match w.write(at, data) {
                Ok(()) => reply.written(data.len() as u32),
                Err(e) => reply.error(e.into()),
            };
        }
        let data = data.to_vec();
        let h = h.clone();
        s.rt.clone().spawn(async move {
            let w = tri!(reply, s.work(&h).await);
            let at = if append { w.size().max(offset) } else { offset };
            match w.write(at, &data) {
                Ok(()) => reply.written(data.len() as u32),
                Err(e) => reply.error(e.into()),
            }
        });
    }

    fn flush(&self, _: &Request, _: INodeNo, _: FileHandle, _: LockOwner, reply: ReplyEmpty) {
        reply.ok();
    }

    fn fsync(&self, _: &Request, _: INodeNo, fh: FileHandle, _: bool, reply: ReplyEmpty) {
        let h = tri!(reply, self.0.handle(fh));
        if let Handle::File { work, .. } = &*h
            && let Ok(g) = work.try_lock()
            && let Some(w) = &*g
        {
            tri!(reply, w.sync().map_err(Errno::from));
        }
        reply.ok();
    }

    fn release(&self, _: &Request, _: INodeNo, fh: FileHandle, _: OpenFlags, _: Option<LockOwner>, _: bool, reply: ReplyEmpty) {
        let s = &self.0;
        let h = s.handles.lock().remove(&fh.0);
        if let Some(h) = h
            && let Handle::File { ino, work, .. } = &*h
            && let Ok(mut w) = work.try_lock()
            && w.take().is_some()
            && let Ok(id) = s.id(INodeNo(*ino))
        {
            s.e.close_work(id);
        }
        reply.ok();
    }

    fn opendir(&self, _: &Request, ino: INodeNo, _: OpenFlags, reply: ReplyOpen) {
        let s = &self.0;
        tri!(reply, s.open_now());
        let id = tri!(reply, s.id(ino));
        if !s.e.look(|ix| id == Id::ROOT || ix.is_dir(id)) {
            return reply.error(Errno::ENOTDIR);
        }
        let (up, list) = s.e.look(|ix| (ix.get(id).map_or(Id::ROOT, |i| i.parent), ix.children(id).map(|i| (i.id, i.is_dir(), i.name.clone())).collect::<Vec<_>>()));
        let mut all = vec![(ino.0, FileType::Directory, ".".to_string()), (s.ino(up), FileType::Directory, "..".to_string())];
        all.extend(list.into_iter().map(|(id, dir, name)| (s.ino(id), if dir { FileType::Directory } else { FileType::RegularFile }, name)));
        reply.opened(s.keep(Handle::Dir(all)), FopenFlags::empty());
    }

    fn readdir(&self, _: &Request, _: INodeNo, fh: FileHandle, offset: u64, mut reply: ReplyDirectory) {
        let h = tri!(reply, self.0.handle(fh));
        let Handle::Dir(all) = &*h else { return reply.error(Errno::ENOTDIR) };
        for (n, (ino, kind, name)) in all.iter().enumerate().skip(offset as usize) {
            if reply.add(INodeNo(*ino), n as u64 + 1, *kind, name) {
                break;
            }
        }
        reply.ok();
    }

    fn releasedir(&self, _: &Request, _: INodeNo, fh: FileHandle, _: OpenFlags, reply: ReplyEmpty) {
        self.0.handles.lock().remove(&fh.0);
        reply.ok();
    }

    fn statfs(&self, _: &Request, _: INodeNo, reply: ReplyStatfs) {
        // What's copied in has to fit on this computer until it's up, so its
        // free space is what counts.
        let free = self.0.e.disk_free() / 4096;
        let used = self.0.e.used() / 4096;
        reply.statfs(used + free, free, free, 0, 0, 4096, 255, 4096);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::crypto::RecoveryKey;
    use crate::engine::Limits;
    use crate::remote::Remote;

    /// With a real folder, where the system has them.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_shut_folder_shows_nothing_but_lets_programs_finish() {
        if !Path::new("/dev/fuse").exists() {
            return;
        }
        let d = crate::test_dir();
        let fake = crate::fake::Fake::new(d.path().join("channel"));
        let e = Engine::open(&d.path().join("shelf"), &RecoveryKey::new_random(), Remote::Fake(fake), 1, Limits::default(), 3).unwrap();
        e.start();
        let at = d.path().join("folder");
        let (e2, at2) = (e.clone(), at.clone());
        let (m, _) = tokio::task::spawn_blocking(move || Mount::new(e2, &at2)).await.unwrap().unwrap();
        tokio::task::spawn_blocking(move || {
            use std::io::Write;
            assert_eq!(m.used(), UNIX_EPOCH);
            std::fs::write(at.join("a.txt"), "hello").unwrap();
            assert!(m.used().elapsed().unwrap() < Duration::from_secs(5));
            let mut open = File::create(at.join("b.txt")).unwrap();
            open.write_all(b"one ").unwrap();
            m.shut(true);
            let no = |r: io::Result<()>| assert_eq!(r.unwrap_err().raw_os_error(), Some(libc::EACCES));
            no(std::fs::read_dir(&at).map(|_| ()));
            no(File::open(at.join("a.txt")).map(|_| ()));
            no(std::fs::write(at.join("c.txt"), "x"));
            no(std::fs::remove_file(at.join("a.txt")));
            no(std::fs::rename(at.join("a.txt"), at.join("d.txt")));
            open.write_all(b"two").unwrap();
            drop(open);
            m.shut(false);
            assert_eq!(std::fs::read_to_string(at.join("b.txt")).unwrap(), "one two");
            assert_eq!(std::fs::read_to_string(at.join("a.txt")).unwrap(), "hello");
            assert_eq!(std::fs::read_dir(&at).unwrap().count(), 2);
            drop(m);
            Mount::forget(&at);
            assert!(!at.exists());
        })
        .await
        .unwrap();
        e.stop(Duration::from_secs(5)).await;
    }
}
