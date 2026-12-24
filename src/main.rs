//! Starts Teleshelf, or hands its wishes to the one that's running.

// No black window beside our own.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

use std::path::PathBuf;
use std::process::ExitCode;
use teleshelf::home::Home;
use teleshelf::single::{Wish, claim};

const HELP: &str = "Teleshelf: encrypted files in your own private Telegram channel

teleshelf               open the window
teleshelf FILE…         copy files or folders to the shelf, once
teleshelf --sync FOLDER…
                        keep folders synced: what changes in them goes up
teleshelf --hidden      start with the icon only
teleshelf --quit        quit the one that's running

TELESHELF_HOME=FOLDER keeps everything in that folder, for a second shelf.";

/// On Windows, the program is its own installer: `--install`, `--remove`, or
/// started by a double click under the name it's handed on with.
#[cfg(windows)]
fn install() -> Option<ExitCode> {
    use teleshelf::os;
    let all: Vec<_> = std::env::args_os().skip(1).collect();
    let has = |a: &str| all.iter().any(|x| x == a);
    let asked = all.is_empty() && os::is_installer();
    let end = |r: std::io::Result<()>, what: &str| match r {
        Ok(()) => Some(ExitCode::SUCCESS),
        Err(e) => {
            eprintln!("teleshelf: {what}: {e}");
            if !has("--quiet") && !has("--update") {
                os::say(&format!("{what}: {e}"), false);
            }
            Some(ExitCode::FAILURE)
        }
    };
    if has("--remove") {
        if !has("--quiet") && !os::say("Take Teleshelf off this PC?\n\nYour files stay in the channel, and your settings stay here for the next time.", true) {
            return Some(ExitCode::SUCCESS);
        }
        return end(os::remove(), "Teleshelf couldn't be taken off");
    }
    if asked && !os::say(&format!("Install Teleshelf {} for you?\n\nIt needs no administrator, and other users of this PC aren't affected.", env!("CARGO_PKG_VERSION")), true) {
        return Some(ExitCode::SUCCESS);
    }
    if !asked && !has("--install") {
        // Those from before the last update aren't in use any more.
        os::sweep();
        return None;
    }
    let r = os::install(has("--update")).map(|exe| {
        if !has("--update") && !has("--quiet") {
            let _ = std::process::Command::new(exe).spawn();
        }
    });
    end(r, "Teleshelf couldn't be installed")
}

fn main() -> ExitCode {
    teleshelf::os::begin();
    #[cfg(windows)]
    if let Some(done) = install() {
        return done;
    }
    let mut hidden = false;
    let mut files: Vec<PathBuf> = vec![];
    let mut backup = false;
    let mut wish = Wish::Show;
    for a in std::env::args_os().skip(1) {
        match a.to_str() {
            Some("--hidden") => hidden = true,
            Some("--sync" | "--backup") => backup = true,
            Some("--quit") => wish = Wish::Quit,
            Some("--help" | "-h") => {
                println!("{HELP}");
                return ExitCode::SUCCESS;
            }
            Some("--version" | "-V") => {
                println!("Teleshelf {}", env!("CARGO_PKG_VERSION"));
                return ExitCode::SUCCESS;
            }
            Some(o) if o.starts_with("--") => {
                eprintln!("teleshelf: what's {o}? Try --help.");
                return ExitCode::FAILURE;
            }
            _ => files.push(std::path::absolute(&a).unwrap_or_else(|_| a.into())),
        }
    }
    if !files.is_empty() {
        wish = if backup { Wish::Backup(files) } else { Wish::Add(files) };
    }
    let home = Home::find();
    let Some(door) = claim(home.own.as_deref().unwrap_or(""), &wish) else { return ExitCode::SUCCESS };
    if wish == Wish::Quit {
        return ExitCode::SUCCESS;
    }
    let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(4).enable_all().build().expect("threads");
    let r = teleshelf::app::run(home, &rt, door, wish, hidden);
    // Checks that are still waiting for an answer don't hold us up.
    rt.shutdown_timeout(std::time::Duration::from_secs(2));
    teleshelf::single::again();
    match r {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("teleshelf: {e}");
            ExitCode::FAILURE
        }
    }
}
