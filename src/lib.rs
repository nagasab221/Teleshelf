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
pub mod mount;
pub mod os;
pub mod parts;
pub mod passcode;
pub mod remote;
pub mod single;
pub mod tg;
pub mod update;
pub mod video;

/// Temp folders for tests, on the disk: `/tmp` is often in memory, and these
/// tests write a lot.
#[cfg(test)]
pub fn test_dir() -> tempfile::TempDir {
    let d = std::env::var_os("CARGO_TARGET_DIR").map_or_else(|| std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("target"), Into::into).join("test-files");
    std::fs::create_dir_all(&d).unwrap();
    tempfile::tempdir_in(d).unwrap()
}
