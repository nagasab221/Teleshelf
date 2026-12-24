//! Puts a picture on the desktop.

use std::path::Path;
use std::process::{Command, Stdio};

fn run(what: &str, args: &[&str]) -> bool {
    Command::new(what).args(args).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status().is_ok_and(|s| s.success())
}

/// Waits for the desktop: not for the window's thread.
pub fn set(picture: &Path) -> Result<(), &'static str> {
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
