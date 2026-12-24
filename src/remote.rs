//! The channel: the real one, or a pretend one in a folder for tests.

#[cfg(any(test, debug_assertions))]
use crate::fake::Fake;
use crate::tg::{Channel, Message, Patience, Result, Status, Tg, Upload};
use std::sync::Arc;
use tokio::sync::watch;

#[derive(Clone)]
pub enum Remote {
    Tg(Arc<Tg>),
    #[cfg(any(test, debug_assertions))]
    Fake(Arc<Fake>),
}

macro_rules! each {
    ($s:ident, $r:ident => $e:expr) => {
        match $s {
            Remote::Tg($r) => $e,
            #[cfg(any(test, debug_assertions))]
            Remote::Fake($r) => $e,
        }
    };
}

impl Remote {
    pub async fn connect(&self, channel: i64, p: Patience) -> Result<Channel> {
        match self {
            Remote::Tg(t) => {
                t.connect(p).await?;
                let c = t.use_channel(channel, p).await?;
                t.warm_up();
                Ok(c)
            }
            #[cfg(any(test, debug_assertions))]
            Remote::Fake(f) => {
                f.connect(p).await?;
                Ok(Channel { id: channel, title: "Pretend shelf".into() })
            }
        }
    }
    pub fn status(&self) -> watch::Receiver<Status> {
        each!(self, r => r.status())
    }
    pub async fn upload_block(&self, up: &Upload, n: i32, bytes: Vec<u8>) -> Result<()> {
        each!(self, r => r.upload_block(up, n, bytes).await)
    }
    pub async fn send(&self, up: &Upload, name: &str, caption: &str, random: i64) -> Result<Message> {
        each!(self, r => r.send(up, name, caption, random).await)
    }
    pub async fn messages(&self, ids: &[i32], p: Patience) -> Result<Vec<Message>> {
        each!(self, r => r.messages(ids, p).await)
    }
    pub async fn read(&self, msg: i32, at: u64, len: usize, p: Patience) -> Result<Vec<u8>> {
        each!(self, r => r.read(msg, at, len, p).await)
    }
    pub async fn delete(&self, ids: &[i32]) -> Result<()> {
        each!(self, r => r.delete(ids).await)
    }
    pub async fn pin(&self, id: i32, on: bool) -> Result<()> {
        each!(self, r => r.pin(id, on).await)
    }
    pub async fn pinned(&self, p: Patience) -> Result<Option<Message>> {
        each!(self, r => r.pinned(p).await)
    }
    pub async fn newest(&self) -> Result<i32> {
        each!(self, r => r.newest().await)
    }
    pub fn close(&self) {
        each!(self, r => r.close())
    }
}
