//! Linux.

use super::Clock;
use std::fs::{File, Metadata};
use std::io;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::MetadataExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

pub use std::os::unix::fs::FileExt;

/// What the file manager is called, to people.
pub const FILE_MANAGER: &str = "Dolphin";
pub const SHOW_IN: &str = "Show in file manager";
/// Where icons of running programs are.
pub const PANEL: &str = "panel";
/// What the folder needs, if it isn't there.
pub const NO_MPV: &str = "To play videos here, install mpv. Until then they open with another program.";

// ---- paths ----

/// For the database.
pub fn bytes_of(p: &Path) -> Vec<u8> {
    p.as_os_str().as_bytes().to_vec()
}
pub fn path_of(b: Vec<u8>) -> PathBuf {
    PathBuf::from(std::ffi::OsString::from_vec(b))
}

pub fn home() -> PathBuf {
    std::env::var_os("HOME").map_or_else(|| "/".into(), PathBuf::from)
}
fn xdg(var: &str, or: &str) -> PathBuf {
    std::env::var_os(var).map(PathBuf::from).filter(|p| p.is_absolute()).unwrap_or_else(|| home().join(or))
}
pub fn config_dir() -> PathBuf {
    xdg("XDG_CONFIG_HOME", ".config").join("teleshelf")
}
pub fn data_dir() -> PathBuf {
    xdg("XDG_DATA_HOME", ".local/share").join("teleshelf")
}
/// Gone when the computer is off, and only for this user.
pub fn brief_dir() -> Option<PathBuf> {
    std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from).filter(|p| p.is_dir())
}
/// The one true path of something that's there.
pub fn real(p: &Path) -> io::Result<PathBuf> {
    std::fs::canonicalize(p)
}
/// Where the installer puts the program.
pub fn installed() -> Option<PathBuf> {
    Some(PathBuf::from(std::env::var_os("HOME")?).join(".local/bin/teleshelf"))
}

// ---- files ----

/// When a file was changed, in seconds and nanoseconds.
pub fn changed(m: &Metadata) -> (i64, i64) {
    (m.mtime(), m.mtime_nsec())
}
/// When a file was used, in seconds.
pub fn used(m: &Metadata) -> u64 {
    m.atime() as u64
}
/// The bytes it takes up on the disk.
pub fn room(_: &Path, m: &Metadata) -> u64 {
    m.blocks() * 512
}
/// Room left on the disk a path is on, or will be on.
pub fn free_at(p: &Path) -> Option<u64> {
    let p = p.ancestors().find(|p| p.exists())?;
    let p = std::ffi::CString::new(p.as_os_str().as_bytes()).ok()?;
    // SAFETY: a plain struct of numbers, filled by the call.
    let mut v: libc::statvfs = unsafe { std::mem::zeroed() };
    (unsafe { libc::statvfs(p.as_ptr(), &mut v) } == 0).then_some(v.f_bavail as u64 * v.f_frsize as u64)
}
/// So that parts that were never written take no room. They don't here.
pub fn make_sparse(_: &File) {}
/// Gives the room of this piece back; it reads as zeros then.
pub fn punch(f: &File, from: u64, len: u64) {
    use std::os::fd::AsRawFd;
    // SAFETY: only numbers, and a file that's open.
    unsafe { libc::fallocate(f.as_raw_fd(), libc::FALLOC_FL_PUNCH_HOLE | libc::FALLOC_FL_KEEP_SIZE, from as i64, len as i64) };
}
/// Makes a new file, for this user only if it's private.
pub fn make_file(p: &Path, private: bool) -> io::Result<File> {
    use std::os::unix::fs::OpenOptionsExt;
    File::options().write(true).create_new(true).mode(if private { 0o600 } else { 0o644 }).open(p)
}

// ---- time ----

pub fn clock(ms: i64) -> Clock {
    let secs: libc::time_t = ms.div_euclid(1000);
    // SAFETY: a plain struct, filled by the call.
    let mut t: libc::tm = unsafe { std::mem::zeroed() };
    unsafe { libc::localtime_r(&secs, &mut t) };
    Clock { year: t.tm_year + 1900, month: t.tm_mon as u8, day: t.tm_mday as u8, week: t.tm_wday as u8, hour: t.tm_hour as u8, minute: t.tm_min as u8 }
}

// ---- other programs ----

/// Unpacks things.
pub fn tar() -> Command {
    Command::new("tar")
}
/// A program that works out of sight.
pub fn quiet(what: &str) -> Command {
    Command::new(what)
}
/// The same, giving way to everything else.
pub fn patient(what: &str) -> Command {
    let mut c = Command::new("nice");
    c.args(["-n", "19", what]);
    c
}

/// Opens a file, folder or address in the program meant for it.
pub fn open_outside(what: impl AsRef<std::ffi::OsStr>) {
    let r = Command::new("xdg-open").arg(what).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn();
    if let Ok(mut c) = r {
        std::thread::spawn(move || c.wait());
    }
}

/// Opens the file manager with this file chosen.
pub fn reveal(p: &Path) {
    let uri: String = p.to_string_lossy().bytes().map(|b| if b.is_ascii_alphanumeric() || b"/-_.~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect();
    let ok = Command::new("dbus-send").args(["--session", "--print-reply", "--reply-timeout=4000", "--dest=org.freedesktop.FileManager1", "/org/freedesktop/FileManager1", "org.freedesktop.FileManager1.ShowItems"]).arg(format!("array:string:file://{uri}")).arg("string:").stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn();
    let p = p.to_path_buf();
    std::thread::spawn(move || {
        if !ok.is_ok_and(|mut c| c.wait().is_ok_and(|s| s.success()))
            && let Some(d) = p.parent()
        {
            open_outside(d);
        }
    });
}

/// Something in this folder changed. File managers see that by themselves.
pub fn folder_changed(_: &Path) {}

/// Before anything else: what the system wants to know about the program.
pub fn begin() {
    // Large pictures leave holes behind that glibc keeps for itself. Big
    // pieces taken straight from the system go back to it at once.
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    // SAFETY: before any other thread starts; only sets numbers.
    unsafe {
        libc::mallopt(libc::M_MMAP_THRESHOLD, 1 << 20);
        libc::mallopt(libc::M_ARENA_MAX, 2);
    }
}

/// Starts the program in the place of this one.
pub fn start_again(mut c: Command) -> io::Error {
    std::os::unix::process::CommandExt::exec(&mut c)
}

// ---- one at a time ----

fn socket(tag: &str) -> PathBuf {
    let dir = std::env::var_os("XDG_RUNTIME_DIR").map_or_else(std::env::temp_dir, PathBuf::from);
    dir.join(format!("teleshelf{tag}.sock"))
}

/// Tells the one that's running. False if there's none.
pub fn tell(tag: &str, b: &[u8]) -> bool {
    use std::io::Write;
    UnixStream::connect(socket(tag)).is_ok_and(|mut s| s.write_all(b).is_ok())
}

/// Where wishes come in.
pub struct Ear {
    listener: UnixListener,
    path: PathBuf,
}

impl Ear {
    pub fn new(tag: &str) -> Option<Ear> {
        let path = socket(tag);
        // Two that start at once mustn't take it from each other.
        let lock = File::options().write(true).create(true).truncate(false).open(path.with_extension("lock")).ok()?;
        // SAFETY: a file that's open.
        if unsafe { libc::flock(std::os::fd::AsRawFd::as_raw_fd(&lock), libc::LOCK_EX) } != 0 || UnixStream::connect(&path).is_ok() {
            return None;
        }
        // Nobody answers there any more.
        let _ = std::fs::remove_file(&path);
        Some(Ear { listener: UnixListener::bind(&path).ok()?, path })
    }

    /// Hears all there is, for as long as the program runs.
    pub fn listen(self, got: impl Fn(Vec<u8>)) {
        use std::io::Read;
        for s in self.listener.incoming() {
            let Ok(mut s) = s else { continue };
            let _ = s.set_read_timeout(Some(std::time::Duration::from_secs(2)));
            let mut b = vec![];
            let _ = s.read_to_end(&mut b);
            got(b);
        }
    }
}

impl Drop for Ear {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

// ---- the desktop ----

/// The two ways to add something, in Dolphin's menu.
pub fn set_menu(exe: &Path, on: bool) {
    write_menu(&xdg("XDG_DATA_HOME", ".local/share").join("kio/servicemenus"), exe, on);
}

pub fn set_autostart(on: bool) {
    let p = xdg("XDG_CONFIG_HOME", ".config").join("autostart/teleshelf.desktop");
    if !on {
        let _ = std::fs::remove_file(p);
        return;
    }
    let Ok(exe) = std::env::current_exe() else { return };
    let exe = exe.to_string_lossy().replace('\\', "\\\\").replace('"', "\\\"").replace('%', "%%");
    let _ = std::fs::create_dir_all(p.parent().expect("it has one"));
    let _ = std::fs::write(p, format!("[Desktop Entry]\nType=Application\nName=Teleshelf\nIcon=teleshelf\nExec=\"{exe}\" --hidden\nX-GNOME-Autostart-enabled=true\n"));
}

fn write_menu(dir: &Path, exe: &Path, on: bool) {
    use crate::home::{ONCE, SYNCED};
    use std::os::unix::fs::PermissionsExt;
    let exe = exe.to_string_lossy().replace('\\', "\\\\").replace('"', "\\\"").replace('%', "%%");
    let all = [
        ("send-to-teleshelf.desktop", "application/octet-stream;inode/directory;", "send", ONCE, "edit-copy", ""),
        ("back-up-with-teleshelf.desktop", "inode/directory;", "backup", SYNCED, "folder-sync", "--sync "),
    ];
    for (file, kinds, action, name, icon, with) in all {
        let p = dir.join(file);
        if !on {
            let _ = std::fs::remove_file(p);
            continue;
        }
        let s = format!("[Desktop Entry]\nType=Service\nMimeType={kinds}\nX-KDE-ServiceTypes=KonqPopupMenu/Plugin\nActions={action};\nX-KDE-Priority=TopLevel\n\n[Desktop Action {action}]\nName={name}\nIcon={icon}\nExec=\"{exe}\" {with}%F\n");
        if std::fs::read_to_string(&p).is_ok_and(|was| was == s) {
            continue;
        }
        let _ = std::fs::create_dir_all(dir);
        // Dolphin only trusts those that may be run.
        if std::fs::write(&p, s).is_ok() {
            let _ = std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755));
        }
    }
}

/// Puts a picture on the desktop. Waits for it: not for the window's thread.
pub fn set_wallpaper(picture: &Path) -> Result<(), &'static str> {
    let run = |what: &str, args: &[&str]| Command::new(what).args(args).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status().is_ok_and(|s| s.success());
    let desk = std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default().to_uppercase();
    let path = picture.to_str().ok_or("That path can't be used.")?;
    let there = if desk.contains("KDE") {
        run("plasma-apply-wallpaperimage", &[path])
    } else if ["GNOME", "UNITY", "BUDGIE", "CINNAMON"].iter().any(|d| desk.contains(d)) {
        let at = if desk.contains("CINNAMON") { "org.cinnamon.desktop.background" } else { "org.gnome.desktop.background" };
        let uri = crate::app::clip::address(picture);
        // The dark one isn't there everywhere.
        run("gsettings", &["set", at, "picture-uri-dark", &uri]);
        run("gsettings", &["set", at, "picture-uri", &uri])
    } else {
        return Err("Teleshelf can't set the wallpaper on this desktop yet. Save a copy and set it there.");
    };
    if there { Ok(()) } else { Err("The desktop didn't take the wallpaper.") }
}

/// The system's password store (KWallet, GNOME Keyring and others).
pub mod store {
    use super::super::Shut;
    use secret_service::{EncryptionType, Error, SecretService};
    use std::collections::HashMap;
    use std::time::{Duration, Instant};
    use zbus::fdo::DBusProxy;

    const NAME: &str = "org.freedesktop.secrets";
    /// What to start for it. KDE's store has that name only once it runs, and
    /// can't be started by it.
    const START: [&str; 2] = [NAME, "org.kde.secretservicecompat"];
    /// How long the store may take to be there after the login.
    const PATIENCE: Duration = Duration::from_secs(15);

    fn about(name: &str) -> HashMap<&str, &str> {
        HashMap::from([("application", "teleshelf"), ("shelf", name)])
    }

    /// Connects to the store. It's started if it isn't running, and waited for
    /// that long: at login, Teleshelf can be there before it.
    async fn connect(patience: Duration) -> anyhow::Result<SecretService<'static>> {
        let conn = zbus::Connection::session().await.map_err(|_| Shut::Missing)?;
        let bus = DBusProxy::new(&conn).await?;
        let since = Instant::now();
        while !bus.name_has_owner(NAME.try_into()?).await? {
            for n in START {
                let _ = bus.start_service_by_name(n.try_into()?, 0).await;
            }
            if bus.name_has_owner(NAME.try_into()?).await? {
                break;
            }
            anyhow::ensure!(since.elapsed() < patience, Shut::Missing);
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
        Ok(SecretService::connect_with_existing(EncryptionType::Dh, conn).await?)
    }

    /// `asks` goes first when the store has to ask for its password.
    pub async fn load(name: &str, asks: impl Future<Output = ()>) -> anyhow::Result<Option<Vec<u8>>> {
        let ss = connect(PATIENCE).await?;
        let found = ss.search_items(about(name)).await?;
        let item = match (found.unlocked.first(), found.locked.first()) {
            (Some(i), _) => i,
            (None, Some(i)) => {
                asks.await;
                match i.unlock().await {
                    Err(Error::Prompt | Error::PromptDisconnected) => anyhow::bail!(Shut::Locked),
                    r => r?,
                }
                i
            }
            _ => return Ok(None),
        };
        Ok(Some(item.get_secret().await?))
    }

    pub async fn save(name: &str, secret: &[u8]) -> anyhow::Result<()> {
        let ss = connect(Duration::from_secs(2)).await?;
        let c = ss.get_default_collection().await?;
        if c.is_locked().await? {
            c.unlock().await?;
        }
        c.create_item("Teleshelf", about(name), secret, true, "application/json").await?;
        // Trust, but check: some stores say yes and keep nothing.
        anyhow::ensure!(load(name, async {}).await?.as_deref() == Some(secret), "the password store didn't keep it");
        Ok(())
    }

    pub async fn remove(name: &str) -> anyhow::Result<()> {
        let ss = connect(Duration::from_secs(2)).await?;
        for i in ss.search_items(about(name)).await?.unlocked {
            i.delete().await?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_menu_comes_and_goes() {
        let d = crate::test_dir();
        super::write_menu(d.path(), "/opt/my apps/teleshelf".as_ref(), true);
        let s = std::fs::read_to_string(d.path().join("back-up-with-teleshelf.desktop")).unwrap();
        assert!(s.contains("Exec=\"/opt/my apps/teleshelf\" --sync %F") && s.contains("MimeType=inode/directory;\n"), "{s}");
        super::write_menu(d.path(), "/opt/my apps/teleshelf".as_ref(), false);
        assert_eq!(std::fs::read_dir(d.path()).unwrap().count(), 0);
    }
}
