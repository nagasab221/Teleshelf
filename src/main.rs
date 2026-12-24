//! Starts Teleshelf, or hands its wishes to the one that's running.

use std::path::PathBuf;
use std::process::ExitCode;
use teleshelf::home::Home;
use teleshelf::single::{Wish, claim};

const HELP: &str = "Teleshelf: encrypted files in your own private Telegram channel

teleshelf               open the window
teleshelf FILE…         copy files or folders to the shelf, once
teleshelf --sync FOLDER…
                        keep folders synced: what changes in them goes up
teleshelf --hidden      start with the icon in the panel only
teleshelf --quit        quit the one that's running

TELESHELF_HOME=FOLDER keeps everything in that folder, for a second shelf.";

fn main() -> ExitCode {
    give_memory_back();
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

/// Large pictures leave holes behind that glibc keeps for itself. Big pieces
/// taken straight from the system go back to it at once.
fn give_memory_back() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    // Before any other thread starts; only sets numbers.
    unsafe {
        libc::mallopt(libc::M_MMAP_THRESHOLD, 1 << 20);
        libc::mallopt(libc::M_ARENA_MAX, 2);
    }
}
