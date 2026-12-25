//! The shelf as an ordinary folder.

#[cfg(target_os = "linux")]
mod fuse;
#[cfg(target_os = "linux")]
pub use fuse::*;

#[cfg(windows)]
mod waits;
#[cfg(windows)]
mod winfsp;
#[cfg(windows)]
pub use winfsp::*;
