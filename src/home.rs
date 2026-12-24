//! What Teleshelf keeps on this computer: settings, secrets, and where.

use crate::crypto::{self, RecoveryKey};
use crate::engine::{Engine, Limits};
use crate::model::PART_BLOCKS;
use crate::passcode::{Kept, Lock, Sealed};
use crate::remote::Remote;
use crate::tg::{Creds, Login, Tg};
use anyhow::Context;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::Arc;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// 0 until it's set up.
    pub channel: i64,
    pub channel_title: String,
    pub bot: String,
    pub folder: PathBuf,
    /// Whether the folder is shown at all.
    pub folder_on: bool,
    pub limits: Limits,
    /// Whether the light theme is on; which one that is, is kept for both.
    pub light: bool,
    pub night: Theme,
    pub day: Theme,
    /// 0 for the theme's own colour, else one of the others.
    pub accent: u8,
    pub back: Back,
    /// How much a picture behind the files is darkened, 0 to 80.
    pub back_dim: u8,
    pub back_blur: bool,
    /// When something last changed that goes along with the account.
    pub changed: i64,
    pub look: Look,
    pub view: View,
    pub about: bool,
    /// Closing the window leaves it running.
    pub tray: bool,
    pub autostart: bool,
    /// Teleshelf in the right-click menu of the file manager.
    pub menu: bool,
    /// Minutes until the passcode is asked for again, 0 for never.
    pub lock_after: u32,
    pub size: (f32, f32),
    /// How wide the column with the folders is.
    pub side: f32,
    /// Whether to look for new versions by itself.
    pub updates: bool,
    /// The version that ran last.
    pub version: String,
    pub paused: bool,
    /// Of films, 0 to 100.
    pub volume: f64,
    pub muted: bool,
    /// Of music and recordings.
    pub speed: f64,
    /// How large photos and cards are: 1 is as usual.
    pub tile: f32,
    /// How a folder or page is sorted, if not as usual, and whether downwards.
    pub sorts: std::collections::BTreeMap<String, (SortBy, bool)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum SortBy {
    Name,
    Size,
    Added,
    Changed,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Theme {
    #[default]
    Night,
    Black,
    Mocha,
    Sepia,
    Day,
    Paper,
}

impl Theme {
    pub const ALL: [(Theme, &str); 6] = [(Theme::Night, "Night"), (Theme::Black, "Midnight"), (Theme::Mocha, "Mocha"), (Theme::Sepia, "Sepia"), (Theme::Day, "Day"), (Theme::Paper, "Paper")];
    pub fn is_light(self) -> bool {
        matches!(self, Theme::Day | Theme::Paper)
    }
    pub fn name(self) -> &'static str {
        Theme::ALL.iter().find(|t| t.0 == self).map_or("", |t| t.1)
    }
}

/// What's behind the files.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Back {
    /// The little drawings.
    #[default]
    Pattern,
    Plain,
    /// One's own.
    Picture,
}

/// The part of the settings that's worth having on every device. It's kept
/// in the account, sealed like the rest.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Shared {
    pub changed: i64,
    pub light: bool,
    pub night: Theme,
    pub day: Theme,
    pub accent: u8,
    pub back: Back,
    pub back_dim: u8,
    pub back_blur: bool,
    pub look: Look,
    pub view: View,
    pub about: bool,
    pub up: u64,
    pub down: u64,
    pub trash_days: u32,
    pub small: bool,
    pub lock_after: u32,
    /// The spare channel and its name, 0 for none.
    pub spare: (i64, String),
}

impl Settings {
    pub fn theme(&self) -> Theme {
        if self.light { self.day } else { self.night }
    }
    pub fn set_theme(&mut self, t: Theme) {
        self.light = t.is_light();
        if self.light { self.day = t } else { self.night = t }
    }

    pub fn shared(&self, spare: (i64, String)) -> Shared {
        let l = &self.limits;
        Shared {
            changed: self.changed,
            light: self.light,
            night: self.night,
            day: self.day,
            accent: self.accent,
            back: self.back,
            back_dim: self.back_dim,
            back_blur: self.back_blur,
            look: self.look,
            view: self.view,
            about: self.about,
            up: l.up,
            down: l.down,
            trash_days: l.trash_days,
            small: l.small,
            lock_after: self.lock_after,
            spare,
        }
    }
    /// Takes them over as they were on another device.
    pub fn take(&mut self, s: &Shared) {
        (self.changed, self.light, self.accent) = (s.changed, s.light, s.accent);
        self.night = if s.night.is_light() { Theme::Night } else { s.night };
        self.day = if s.day.is_light() { s.day } else { Theme::Day };
        (self.back, self.back_dim, self.back_blur) = (s.back, s.back_dim.min(80), s.back_blur);
        (self.look, self.view, self.about, self.lock_after) = (s.look, s.view, s.about, s.lock_after);
        let l = &mut self.limits;
        (l.up, l.down, l.trash_days, l.small) = (s.up, s.down, s.trash_days, s.small);
    }
}

/// How the window is laid out.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Look {
    /// Folders are chats, files are messages in them.
    #[default]
    Chat,
    /// Like a cloud drive: a tree of folders, and cards.
    Cloud,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum View {
    #[default]
    Chat,
    List,
    Wall,
}

impl Default for Settings {
    fn default() -> Settings {
        Settings { channel: 0, channel_title: String::new(), bot: String::new(), folder: home().join("Teleshelf"), folder_on: true, limits: Limits::default(), light: false, night: Theme::Night, day: Theme::Day, accent: 0, back: Back::Pattern, back_dim: 35, back_blur: false, changed: 0, look: Look::Chat, view: View::Chat, about: true, tray: true, autostart: true, menu: true, lock_after: 60, size: (1180.0, 760.0), side: 228.0, updates: true, version: String::new(), paused: false, volume: 100.0, muted: false, speed: 1.0, tile: 1.0, sorts: Default::default() }
    }
}

/// Everything that must stay secret. It's in the system's password store.
#[derive(Clone, Serialize, Deserialize)]
pub struct Secrets {
    pub api_id: i32,
    pub api_hash: String,
    pub bot_token: String,
    pub key: [u8; 16],
    /// Where they're also saved, if there's an account.
    #[serde(default)]
    pub account: Option<crate::account::Account>,
    /// The passcode, if one is set. Then they're only kept locked with it.
    #[serde(skip)]
    pub lock: Option<Lock>,
}

impl Secrets {
    pub fn creds(&self) -> Creds {
        Creds { api_id: self.api_id, api_hash: self.api_hash.clone(), bot_token: self.bot_token.clone() }
    }
    pub fn recovery(&self) -> RecoveryKey {
        RecoveryKey::from_bytes(self.key)
    }
}

fn home() -> PathBuf {
    std::env::var_os("HOME").map_or_else(|| "/".into(), PathBuf::from)
}

fn xdg(var: &str, or: &str) -> PathBuf {
    std::env::var_os(var).map(PathBuf::from).filter(|p| p.is_absolute()).unwrap_or_else(|| home().join(or))
}

/// The folders. `TELESHELF_HOME` puts everything in one place instead, for a
/// second shelf or for trying things.
#[derive(Clone, Debug)]
pub struct Home {
    pub config: PathBuf,
    pub data: PathBuf,
    /// A place of its own, so its secrets must be told apart too.
    pub own: Option<String>,
}

impl Home {
    pub fn find() -> Home {
        match std::env::var_os("TELESHELF_HOME") {
            Some(h) => {
                let h = std::path::absolute(h).unwrap_or_default();
                Home { config: h.clone(), data: h.join("shelf"), own: Some(blake3::hash(h.to_string_lossy().as_bytes()).to_hex()[..12].to_string()) }
            }
            None => Home { config: xdg("XDG_CONFIG_HOME", ".config").join("teleshelf"), data: xdg("XDG_DATA_HOME", ".local/share").join("teleshelf"), own: None },
        }
    }

    fn settings_path(&self) -> PathBuf {
        self.config.join("settings.json")
    }
    pub fn settings(&self) -> Settings {
        std::fs::read(self.settings_path()).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
    }
    pub fn save(&self, s: &Settings) -> std::io::Result<()> {
        std::fs::create_dir_all(&self.config)?;
        write_safely(&self.settings_path(), &serde_json::to_vec_pretty(s).expect("settings are plain"), 0o644)
    }

    /// Where other programs open files from while the folder is off. Nobody
    /// comes across it, and it's gone when the computer is off.
    pub fn hidden_folder(&self) -> PathBuf {
        let name = self.own.as_ref().map_or_else(|| "teleshelf".into(), |o| format!("teleshelf-{o}"));
        std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from).filter(|p| p.is_dir()).map_or_else(|| self.data.join("open"), |p| p.join(name))
    }

    // ---- secrets ----

    fn secrets_file(&self) -> PathBuf {
        self.config.join("secrets.json")
    }

    /// `Ok(None)`: there are none. An error: they can't be reached, which
    /// isn't the same.
    pub async fn secrets(&self) -> anyhow::Result<Option<Kept>> {
        if let Ok(b) = std::fs::read(self.secrets_file()) {
            return Ok(Some(serde_json::from_slice(&b).context("secrets.json is damaged")?));
        }
        if self.in_file() {
            return Ok(None);
        }
        let text = store::load(&self.name()).await?;
        Ok(match text {
            Some(t) => Some(serde_json::from_slice(&t).context("the entry in the password store is damaged")?),
            None => None,
        })
    }

    /// Says whether they went to the password store; if there is none, they
    /// are in a file only this user can read.
    pub async fn keep_secrets(&self, s: &Secrets) -> anyhow::Result<bool> {
        let text = Home::secrets_text(s)?;
        if !self.in_file() {
            match store::save(&self.name(), &text).await {
                Ok(()) => {
                    let _ = std::fs::remove_file(self.secrets_file());
                    return Ok(true);
                }
                Err(e) => eprintln!("teleshelf: no password store: {e}"),
            }
        }
        self.write_secrets(s)?;
        Ok(false)
    }

    fn secrets_text(s: &Secrets) -> anyhow::Result<Vec<u8>> {
        Ok(match &s.lock {
            Some(l) => serde_json::to_vec(&Sealed::new(s, l))?,
            None => serde_json::to_vec(s)?,
        })
    }
    /// Into a file.
    pub(crate) fn write_secrets(&self, s: &Secrets) -> anyhow::Result<()> {
        std::fs::create_dir_all(&self.config)?;
        write_safely(&self.secrets_file(), &Home::secrets_text(s)?, 0o600)?;
        Ok(())
    }

    pub async fn forget_secrets(&self) {
        let _ = std::fs::remove_file(self.secrets_file());
        let _ = std::fs::remove_file(self.data.join("login"));
        if !self.in_file() {
            let _ = store::remove(&self.name()).await;
        }
    }

    /// There was no password store to put them in.
    pub fn had_no_store(&self) -> bool {
        !self.in_file() && self.secrets_file().exists()
    }

    fn in_file(&self) -> bool {
        std::env::var_os("TELESHELF_SECRETS_IN_FILE").is_some()
    }
    fn name(&self) -> String {
        self.own.clone().unwrap_or_else(|| "main".into())
    }

    // ---- the login, sealed ----

    pub fn login(&self, key: &RecoveryKey) -> Option<Login> {
        let b = std::fs::read(self.data.join("login")).ok()?;
        serde_json::from_slice(&crypto::open(&key.label_key(), b"login", &b).ok()?).ok()
    }
    pub fn keep_login(&self, key: &RecoveryKey, l: &Login) {
        let _ = std::fs::create_dir_all(&self.data);
        let b = crypto::seal(&key.label_key(), b"login", &serde_json::to_vec(l).expect("a login is plain"));
        let _ = write_safely(&self.data.join("login"), &b, 0o600);
    }

    /// Opens the shelf that was set up. Doesn't connect yet.
    pub fn open(&self, set: &Settings, sec: &Secrets) -> anyhow::Result<(Arc<Engine>, Option<Arc<Tg>>)> {
        std::fs::create_dir_all(&self.data)?;
        #[cfg(any(test, debug_assertions))]
        if let Some(d) = std::env::var_os("TELESHELF_PRETEND") {
            // The pretend spare channel, once it took the place of the main one.
            let d = std::path::PathBuf::from(d);
            let f = crate::fake::Fake::new(if set.channel == 777 { d.join("spare") } else { d });
            let speed = std::env::var("TELESHELF_PRETEND_SPEED").ok().and_then(|s| s.parse().ok()).unwrap_or(0);
            f.speed.store(speed, std::sync::atomic::Ordering::Relaxed);
            return Ok((Engine::open(&self.data, &sec.recovery(), Remote::Fake(f), 1, set.limits.clone(), PART_BLOCKS)?, None));
        }
        let tg = Tg::new(sec.creds(), self.login(&sec.recovery()));
        let e = Engine::open(&self.data, &sec.recovery(), Remote::Tg(tg.clone()), set.channel, set.limits.clone(), PART_BLOCKS)?;
        Ok((e, Some(tg)))
    }

    /// Forgets the shelf on this computer. The channel isn't touched.
    pub async fn leave(&self) -> anyhow::Result<()> {
        self.forget_secrets().await;
        for f in ["shelf.db", "shelf.db-wal", "shelf.db-shm", "backups.db", "backups.db-wal", "backups.db-shm", "login"] {
            let _ = std::fs::remove_file(self.data.join(f));
        }
        for d in ["cache", "thumbs", "work"] {
            let _ = std::fs::remove_dir_all(self.data.join(d));
        }
        let mut s = self.settings();
        s.channel = 0;
        s.channel_title.clear();
        s.bot.clear();
        self.save(&s)?;
        Ok(())
    }

    // ---- the right-click menu ----

    /// The two ways to add something, in Dolphin's menu.
    pub fn set_menu(&self, on: bool) {
        // A second shelf has none.
        if self.own.is_some() {
            return;
        }
        let Ok(exe) = std::env::current_exe() else { return };
        write_menu(&xdg("XDG_DATA_HOME", ".local/share").join("kio/servicemenus"), &exe, on);
    }

    // ---- starting at login ----

    pub fn set_autostart(&self, on: bool) {
        if self.own.is_some() {
            return;
        }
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
}

/// The names there: which one happens once, and which goes on.
pub const ONCE: &str = "Copy to Teleshelf once";
pub const SYNCED: &str = "Keep synced with Teleshelf";

fn write_menu(dir: &Path, exe: &Path, on: bool) {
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

/// For the recovery key, where the person wants it.
pub fn write_private(p: &Path, b: &[u8]) -> std::io::Result<()> {
    write_safely(p, b, 0o600)
}

/// All of it or nothing, even if the power goes.
fn write_safely(p: &Path, b: &[u8], mode: u32) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let tmp = p.with_extension("new");
    let _ = std::fs::remove_file(&tmp);
    let mut f = std::fs::OpenOptions::new().write(true).create_new(true).mode(mode).open(&tmp)?;
    f.write_all(b)?;
    f.sync_all()?;
    std::fs::rename(tmp, p)
}

/// The system's password store (KWallet, GNOME Keyring and others).
mod store {
    use secret_service::{EncryptionType, SecretService};
    use std::collections::HashMap;

    fn about(name: &str) -> HashMap<&str, &str> {
        HashMap::from([("application", "teleshelf"), ("shelf", name)])
    }

    pub async fn load(name: &str) -> anyhow::Result<Option<Vec<u8>>> {
        let ss = SecretService::connect(EncryptionType::Dh).await?;
        let found = ss.search_items(about(name)).await?;
        let item = match (found.unlocked.first(), found.locked.first()) {
            (Some(i), _) => i,
            (None, Some(i)) => {
                i.unlock().await?;
                i
            }
            _ => return Ok(None),
        };
        Ok(Some(item.get_secret().await?))
    }

    pub async fn save(name: &str, secret: &[u8]) -> anyhow::Result<()> {
        let ss = SecretService::connect(EncryptionType::Dh).await?;
        let c = ss.get_default_collection().await?;
        if c.is_locked().await? {
            c.unlock().await?;
        }
        c.create_item("Teleshelf", about(name), secret, true, "application/json").await?;
        // Trust, but check: some stores say yes and keep nothing.
        anyhow::ensure!(load(name).await?.as_deref() == Some(secret), "the password store didn't keep it");
        Ok(())
    }

    pub async fn remove(name: &str) -> anyhow::Result<()> {
        let ss = SecretService::connect(EncryptionType::Dh).await?;
        for i in ss.search_items(about(name)).await?.unlocked {
            i.delete().await?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod menu_tests {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn older_settings_keep_their_colours() {
        let s: Settings = serde_json::from_str(r#"{"channel":5,"light":true,"look":"Cloud","limits":{"cache":7}}"#).unwrap();
        assert_eq!((s.theme(), s.back, s.changed, s.limits.cache, s.limits.small), (Theme::Day, Back::Pattern, 0, 7, true));
    }

    #[test]
    fn settings_go_along_with_the_account() {
        let mut a = Settings { changed: 9, back: Back::Picture, back_dim: 50, accent: 3, look: Look::Cloud, lock_after: 5, ..Default::default() };
        a.set_theme(Theme::Sepia);
        a.limits.trash_days = 7;
        let there: Shared = serde_json::from_str(&serde_json::to_string(&a.shared((4, "Spare".into()))).unwrap()).unwrap();
        let mut b = Settings { channel: 8, folder_on: false, ..Default::default() };
        b.limits.cache = 123;
        b.take(&there);
        assert_eq!(b.shared((4, "Spare".into())), there);
        assert_eq!((b.theme(), b.look, b.limits.trash_days, b.lock_after), (Theme::Sepia, Look::Cloud, 7, 5));
        // What belongs to one computer stays its own.
        assert_eq!((b.channel, b.limits.cache, b.folder_on), (8, 123, false));
        // Nonsense from elsewhere can't mix up day and night.
        let odd: Shared = serde_json::from_str(r#"{"night":"Paper","day":"Mocha","back_dim":255}"#).unwrap();
        b.take(&odd);
        assert_eq!((b.night, b.day, b.back_dim), (Theme::Night, Theme::Day, 80));
    }
}
