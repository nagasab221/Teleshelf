pub mod account;
pub mod app;
pub mod cache;
pub mod crypto;
pub mod engine;
#[cfg(any(test, debug_assertions))]
pub mod fake;
pub mod home;
pub mod index;
pub mod media;
pub mod model;
#[cfg(target_os = "linux")]
pub mod mount;
pub mod parts;
pub mod passcode;
pub mod remote;
pub mod single;
pub mod tg;
pub mod update;
pub mod video;
pub mod wallpaper;

/// Temp folders for tests, on the disk: `/tmp` is often in memory, and these
/// tests write a lot.
#[cfg(test)]
pub fn test_dir() -> tempfile::TempDir {
    let d = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("target/test-files");
    std::fs::create_dir_all(&d).unwrap();
    tempfile::tempdir_in(d).unwrap()
}
