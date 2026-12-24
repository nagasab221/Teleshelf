//! A channel in a folder, for tests and for trying the window without
//! Telegram. It can be slow, lose the connection and refuse things.

use crate::crypto::BLOCK;
use crate::tg::{Doc, Error, Message, Patience, Result, Status, Upload};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::Relaxed};
use std::time::Duration;
use tokio::sync::watch;

#[derive(Default, Serialize, Deserialize)]
struct Book {
    next: i32,
    pinned: Vec<i32>,
    /// Text, document size, name, random id.
    messages: HashMap<i32, (String, Option<u64>, String, i64)>,
}

pub struct Fake {
    dir: PathBuf,
    book: Mutex<Book>,
    blocks: Mutex<HashMap<(i64, i32), Vec<u8>>>,
    status: watch::Sender<Status>,
    pub offline: AtomicBool,
    /// Like the real one, it doesn't know the channel before that.
    joined: AtomicBool,
    /// Milliseconds each request takes.
    pub slow: AtomicU64,
    /// Bytes a second, all together; 0 for as fast as it goes.
    pub speed: AtomicU64,
    lane: tokio::sync::Mutex<()>,
    /// Forget the uploaded blocks this many times before posting.
    pub forget: AtomicU32,
    /// Post, but lose the answer, this many times.
    pub lose: AtomicU32,
    pub sent: AtomicU64,
    pub given: AtomicU64,
    spare: Mutex<Option<Arc<Fake>>>,
}

impl Fake {
    pub fn new(dir: PathBuf) -> Arc<Fake> {
        std::fs::create_dir_all(&dir).expect("a folder for the pretend channel");
        let book = std::fs::read(dir.join("book.json")).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or(Book { next: 1, ..Default::default() });
        let at = dir.join("blocks");
        std::fs::create_dir_all(&at).expect("a folder");
        let blocks = std::fs::read_dir(&at).into_iter().flatten().flatten().filter_map(|f| {
            let name = f.file_name().into_string().ok()?;
            let (file, n) = name.split_once('_')?;
            Some(((file.parse().ok()?, n.parse().ok()?), std::fs::read(f.path()).ok()?))
        });
        let blocks = Mutex::new(blocks.collect());
        Arc::new(Fake { dir, book: Mutex::new(book), blocks, status: watch::channel(Status::default()).0, offline: Default::default(), joined: Default::default(), slow: Default::default(), speed: Default::default(), lane: Default::default(), forget: Default::default(), lose: Default::default(), sent: Default::default(), given: Default::default(), spare: Default::default() })
    }
    fn save(&self, b: &Book) {
        std::fs::write(self.dir.join("book.json"), serde_json::to_vec(b).expect("json")).expect("saving");
    }
    pub fn status(&self) -> watch::Receiver<Status> {
        self.status.subscribe()
    }
    pub fn set_status(&self, s: Status) {
        self.status.send_replace(s);
    }
    pub fn count(&self) -> usize {
        self.book.lock().messages.len()
    }
    pub fn ids(&self) -> Vec<i32> {
        let mut v: Vec<i32> = self.book.lock().messages.keys().copied().collect();
        v.sort();
        v
    }
    pub fn doc_path(&self, id: i32) -> PathBuf {
        self.dir.join(format!("{id}.doc"))
    }

    /// As if somebody passed a file on to the channel. Without a name it's a
    /// photo.
    pub fn forward(&self, name: &str, bytes: &[u8]) -> i32 {
        let mut book = self.book.lock();
        let id = book.next;
        book.next += 1;
        std::fs::write(self.doc_path(id), bytes).expect("saving");
        book.messages.insert(id, ("a caption".into(), Some(bytes.len() as u64), name.into(), i64::from_le_bytes(crate::crypto::random())));
        self.save(&book);
        id
    }
    /// The same with everything that's put in its folder `forward`, to try the
    /// window with.
    fn take_forwards(&self) {
        for f in std::fs::read_dir(self.dir.join("forward")).into_iter().flatten().flatten() {
            let name = f.file_name().to_string_lossy().into_owned();
            let bytes = std::fs::read(f.path()).expect("reading");
            let _ = std::fs::remove_file(f.path());
            self.forward(if name.starts_with("photo-") { "" } else { &name }, &bytes);
        }
    }
    pub async fn preview(&self, msg: i32, p: Patience) -> Result<Option<Vec<u8>>> {
        self.trip(0, p).await?;
        let name = self.book.lock().messages.get(&msg).map(|m| m.2.clone()).unwrap_or_default();
        let (path, name) = (self.doc_path(msg), if name.is_empty() { "a.jpg".into() } else { name });
        Ok(tokio::task::spawn_blocking(move || crate::media::look(&path, &name).0).await.expect("looking doesn't panic"))
    }

    async fn trip(&self, bytes: usize, p: Patience) -> Result<()> {
        let began = std::time::Instant::now();
        tokio::time::sleep(Duration::from_millis(self.slow.load(Relaxed))).await;
        let speed = self.speed.load(Relaxed);
        if speed > 0 && bytes > 0 {
            let _l = self.lane.lock().await;
            tokio::time::sleep(Duration::from_secs_f64(bytes as f64 / speed as f64)).await;
        }
        while self.offline.load(Relaxed) {
            self.status.send_if_modified(|s| !std::mem::replace(&mut s.offline, true));
            if matches!(p, Patience::For(d) if began.elapsed() > d) {
                return Err(Error::Offline("pretend".into()));
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        self.status.send_if_modified(|s| std::mem::replace(&mut s.offline, false));
        Ok(())
    }

    fn message(id: i32, m: &(String, Option<u64>, String, i64)) -> Message {
        Message { id, text: m.0.clone(), doc: m.1.map(|size| Doc::pretend(size, &m.2)), date: 1_700_000_000_000 + id as i64 * 1000 }
    }

    fn drop_blocks(&self, blocks: &mut HashMap<(i64, i32), Vec<u8>>, file: i64) {
        for (k, _) in blocks.extract_if(|k, _| k.0 == file) {
            let _ = std::fs::remove_file(self.dir.join("blocks").join(format!("{}_{}", k.0, k.1)));
        }
    }

    pub async fn upload_block(&self, up: &Upload, n: i32, bytes: Vec<u8>) -> Result<()> {
        self.trip(bytes.len(), Patience::Endless).await?;
        let last = n == up.blocks() - 1;
        assert!(n < up.blocks() && (bytes.len() == BLOCK || last), "block {n} of {} has {} bytes", up.blocks(), bytes.len());
        self.sent.fetch_add(bytes.len() as u64, Relaxed);
        // Like Telegram, it still has them after the program was closed.
        std::fs::write(self.dir.join("blocks").join(format!("{}_{n}", up.file)), &bytes).expect("saving");
        if std::env::var_os("TELESHELF_PRETEND_LOG").is_some() {
            use std::io::Write;
            let f = std::fs::File::options().create(true).append(true).open(self.dir.join("sent.log"));
            let _ = writeln!(f.expect("a log"), "{}_{n} {}", up.file, bytes.len());
        }
        self.blocks.lock().insert((up.file, n), bytes);
        Ok(())
    }

    pub async fn send(&self, up: &Upload, name: &str, caption: &str, random: i64) -> Result<Message> {
        self.trip(0, Patience::Endless).await?;
        assert!(caption.len() <= 1024 && up.bytes <= 2000 << 20);
        let no = |name: &str, value| Err(Error::Rpc(grammers_mtsender::RpcError { code: 400, name: name.into(), value, caused_by: None }));
        let mut book = self.book.lock();
        if let Some((id, m)) = book.messages.iter().find(|(_, m)| m.3 == random) {
            return Ok(Fake::message(*id, m));
        }
        let mut blocks = self.blocks.lock();
        if self.forget.load(Relaxed) > 0 {
            self.forget.fetch_sub(1, Relaxed);
            self.drop_blocks(&mut blocks, up.file);
        }
        let mut doc = Vec::with_capacity(up.bytes as usize);
        for n in 0..up.blocks() {
            let Some(b) = blocks.get(&(up.file, n)) else { return no("FILE_PART_MISSING", Some(n as u32)) };
            doc.extend_from_slice(b);
        }
        assert_eq!(doc.len() as u64, up.bytes);
        self.drop_blocks(&mut blocks, up.file);
        let id = book.next;
        book.next += 1;
        std::fs::write(self.doc_path(id), doc).expect("saving");
        let m = (caption.to_string(), Some(up.bytes), name.to_string(), random);
        let out = Fake::message(id, &m);
        book.messages.insert(id, m);
        self.save(&book);
        Ok(out)
    }

    pub async fn messages(&self, ids: &[i32], p: Patience) -> Result<Vec<Message>> {
        assert!(ids.len() <= 100);
        self.trip(0, p).await?;
        self.take_forwards();
        let book = self.book.lock();
        Ok(ids.iter().filter_map(|id| Some(Fake::message(*id, book.messages.get(id)?))).collect())
    }

    pub async fn connect(&self, p: Patience) -> Result<()> {
        self.trip(0, p).await?;
        self.joined.store(true, Relaxed);
        Ok(())
    }

    pub async fn read(&self, msg: i32, at: u64, len: usize, p: Patience) -> Result<Vec<u8>> {
        if !self.joined.load(Relaxed) {
            return Err(Error::Trouble(crate::tg::Trouble::NoChannel));
        }
        assert!(at % 4096 == 0 && len <= BLOCK && at / (1 << 20) == (at + len as u64 - 1) / (1 << 20), "{at} {len}");
        self.trip(len, p).await?;
        self.given.fetch_add(len as u64, Relaxed);
        use std::os::unix::fs::FileExt;
        let Ok(f) = std::fs::File::open(self.doc_path(msg)) else { return Err(Error::Odd("gone".into())) };
        let mut b = vec![0; len];
        let n = f.read_at(&mut b, at).expect("reading");
        b.truncate(n);
        Ok(b)
    }

    pub async fn delete(&self, ids: &[i32]) -> Result<()> {
        self.trip(0, Patience::Endless).await?;
        let mut book = self.book.lock();
        for id in ids {
            book.messages.remove(id);
            book.pinned.retain(|p| p != id);
            let _ = std::fs::remove_file(self.doc_path(*id));
        }
        self.save(&book);
        Ok(())
    }

    pub async fn pin(&self, id: i32, on: bool) -> Result<()> {
        self.trip(0, Patience::Endless).await?;
        let mut book = self.book.lock();
        book.pinned.retain(|p| *p != id);
        if on {
            book.pinned.push(id);
        }
        self.save(&book);
        Ok(())
    }

    // ---- the spare channel: another one in a folder of this one ----

    /// The spare as a channel of its own, as it's after switching to it.
    pub fn spare(&self) -> Arc<Fake> {
        self.spare.lock().get_or_insert_with(|| Fake::new(self.dir.join("spare"))).clone()
    }
    pub async fn spare_open(&self, channel: i64) -> Result<crate::tg::Channel> {
        self.trip(0, Patience::Endless).await?;
        self.spare().connect(Patience::Endless).await?;
        Ok(crate::tg::Channel { id: channel, title: "Pretend spare".into() })
    }
    pub async fn spare_copy(&self, ids: &[i32]) -> Result<Vec<(i32, i32)>> {
        assert!(ids.len() <= 100);
        self.trip(0, Patience::Endless).await?;
        let (book, to) = (self.book.lock(), self.spare());
        let mut there = to.book.lock();
        let mut out = vec![];
        for id in ids {
            let Some(m) = book.messages.get(id) else { continue };
            let new = there.next;
            there.next += 1;
            std::fs::copy(self.doc_path(*id), to.doc_path(new)).expect("copying");
            there.messages.insert(new, (m.0.clone(), m.1, m.2.clone(), i64::from_le_bytes(crate::crypto::random())));
            out.push((*id, new));
        }
        to.save(&there);
        Ok(out)
    }
    pub async fn spare_send(&self, up: &Upload, name: &str, caption: &str) -> Result<i32> {
        let to = self.spare();
        let l: Vec<_> = self.blocks.lock().extract_if(|k, _| k.0 == up.file).collect();
        to.blocks.lock().extend(l);
        Ok(to.send(up, name, caption, i64::from_le_bytes(crate::crypto::random())).await?.id)
    }
    pub async fn spare_pinned(&self) -> Result<Option<Message>> {
        self.spare().pinned(Patience::Endless).await
    }
    pub async fn spare_read(&self, m: &Message, at: u64, len: usize) -> Result<Vec<u8>> {
        self.spare().read(m.id, at, len, Patience::Endless).await
    }
    pub async fn spare_pin(&self, id: i32) -> Result<()> {
        self.spare().pin(id, true).await
    }
    pub async fn spare_delete(&self, ids: &[i32]) -> Result<()> {
        self.spare().delete(ids).await
    }

    pub async fn pinned(&self, p: Patience) -> Result<Option<Message>> {
        self.trip(0, p).await?;
        let book = self.book.lock();
        Ok(book.pinned.last().and_then(|id| Some(Fake::message(*id, book.messages.get(id)?))))
    }

    pub async fn newest(&self) -> Result<i32> {
        self.trip(0, Patience::Endless).await?;
        let mut book = self.book.lock();
        book.next += 1;
        Ok(book.next - 1)
    }
    pub fn close(&self) {}
}
