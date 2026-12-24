use super::*;
use crate::crypto::BLOCK_PLAIN;
use crate::fake::Fake;
use crate::os::FileExt;

struct Pc {
    dir: tempfile::TempDir,
    e: Arc<Engine>,
}

fn noise(n: usize) -> Vec<u8> {
    let mut x = 0x2545F4914F6CDD1Du64 ^ u64::from_le_bytes(crate::crypto::random());
    (0..n)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            x as u8
        })
        .collect()
}

fn engine(dir: &Path, fake: &Arc<Fake>, key: &RecoveryKey) -> Arc<Engine> {
    // Parts of three blocks, so that small files have several.
    Engine::open(dir, key, Remote::Fake(fake.clone()), 1, Limits::default(), 3).unwrap()
}

fn pc(fake: &Arc<Fake>, key: &RecoveryKey) -> Pc {
    let dir = crate::test_dir();
    let e = engine(dir.path(), fake, key);
    e.start();
    Pc { dir, e }
}

async fn until(what: &str, f: impl Fn() -> bool) {
    let began = Instant::now();
    while !f() {
        assert!(began.elapsed() < Duration::from_secs(40), "waited too long: {what}");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

impl Pc {
    async fn all_up(&self) {
        until("uploads", || self.e.transfers().is_empty()).await;
    }
    async fn text(&self, path: &str) -> Vec<u8> {
        let id = self.e.look(|ix| ix.find(path)).unwrap_or_else(|| panic!("{path} isn't there"));
        let mut out = vec![];
        loop {
            let b = self.e.read(id, out.len() as u64, 700_001, Duration::from_secs(5)).await.unwrap();
            if b.is_empty() {
                return out;
            }
            out.extend(b);
        }
    }
    fn paths(&self) -> Vec<String> {
        let mut v: Vec<String> = self.e.look(|ix| ix.below(Id::ROOT).into_iter().skip(1).map(|i| ix.path(i)).collect());
        v.sort();
        v
    }
    async fn restart(self, fake: &Arc<Fake>, key: &RecoveryKey) -> Pc {
        let Pc { dir, e } = self;
        e.stop(Duration::ZERO).await;
        drop(e);
        let e = engine(dir.path(), fake, key);
        e.start();
        Pc { dir, e }
    }
}

/// The originals are gone, so that everything has to come from the channel.
fn without(files: &[&Path]) {
    files.iter().for_each(|f| std::fs::remove_file(f).unwrap());
}

struct World {
    fake: Arc<Fake>,
    key: RecoveryKey,
    files: tempfile::TempDir,
    _tg: tempfile::TempDir,
}

fn world() -> World {
    let tg = crate::test_dir();
    World { fake: Fake::new(tg.path().join("tg")), key: RecoveryKey::new_random(), files: crate::test_dir(), _tg: tg }
}

impl World {
    fn file(&self, name: &str, size: usize) -> (PathBuf, Vec<u8>) {
        let p = self.files.path().join(name);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        let b = noise(size);
        std::fs::write(&p, &b).unwrap();
        (p, b)
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_file_is_brought_here_whole_before_it_is_opened() {
    let w = world();
    let a = pc(&w.fake, &w.key);
    let size = 4 * BLOCK_PLAIN + 77_777;
    let (p, bytes) = w.file("Report.pdf", size);
    a.e.add_paths(Id::ROOT, vec![p, w.file("empty.txt", 0).0]);
    until("adding", || a.e.look(|ix| ix.all().count()) == 2).await;
    a.all_up().await;
    a.e.publish().await.unwrap();

    let b = pc(&w.fake, &w.key);
    until("restoring", || b.e.is_ready()).await;
    let id = b.e.look(|ix| ix.find("Report.pdf")).unwrap();
    assert!(!b.e.is_here(id) && b.e.is_here(b.e.look(|ix| ix.find("empty.txt")).unwrap()));
    // A piece that's here already isn't fetched again.
    b.e.read(id, 0, 10, Duration::from_secs(5)).await.unwrap();
    let (got, times) = (AtomicU64::new(0), AtomicU64::new(0));
    b.e.bring(id, |n| {
        got.fetch_add(n as u64, Relaxed);
        times.fetch_add(1, Relaxed);
    })
    .await
    .unwrap();
    assert!(b.e.is_here(id));
    let (got, rest) = (got.load(Relaxed), (size - BLOCK_PLAIN) as u64);
    assert!(got >= rest && got < rest + 4096, "{got} of {rest}");
    assert!(times.load(Relaxed) > 10, "told only {} times", times.load(Relaxed));
    assert_eq!(b.text("Report.pdf").await, bytes);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn files_of_every_size_go_up_and_come_back() {
    let w = world();
    let a = pc(&w.fake, &w.key);
    let mut all = vec![];
    let part = 3 * BLOCK_PLAIN;
    for (i, size) in [0, 1, 4096, BLOCK_PLAIN - 1, BLOCK_PLAIN, BLOCK_PLAIN + 1, part - 1, part, part + 1, 4 * part + 77_777].into_iter().enumerate() {
        all.push((format!("Folder/Sub/f{i}.bin"), w.file(&format!("Folder/Sub/f{i}.bin"), size).1));
    }
    a.e.add_paths(Id::ROOT, vec![w.files.path().join("Folder")]);
    until("adding", || a.e.look(|ix| ix.all().count()) == all.len() + 2).await;
    a.all_up().await;
    // Nothing readable in the channel.
    for id in w.fake.ids() {
        let doc = std::fs::read(w.fake.doc_path(id)).unwrap();
        assert!(!all.iter().any(|(_, b)| b.len() > 100 && doc.windows(32).any(|x| x == &b[..32])));
    }
    a.e.publish().await.unwrap();

    let b = pc(&w.fake, &w.key);
    until("restoring", || b.e.is_ready()).await;
    assert_eq!(a.paths(), b.paths());
    for (p, bytes) in &all {
        assert_eq!(&b.text(p).await, bytes, "{p}");
    }
    // Dates come along.
    let at = |x: &Pc| x.e.look(|ix| ix.get(ix.find("Folder/Sub/f4.bin").unwrap()).unwrap().modified);
    assert_eq!(at(&a), at(&b));

    // Whole copies, into a folder.
    let out = crate::test_dir();
    let c = pc(&w.fake, &w.key);
    until("restoring", || c.e.is_ready()).await;
    let folder = c.e.look(|ix| ix.find("Folder")).unwrap();
    c.e.save_copies(&[folder], out.path());
    until("copies", || c.e.transfers().is_empty()).await;
    for (p, bytes) in &all {
        assert_eq!(&std::fs::read(out.path().join(p)).unwrap(), bytes, "{p}");
    }
    c.e.save_copies(&[c.e.look(|ix| ix.find("Folder/Sub/f1.bin")).unwrap()], &out.path().join("Folder/Sub"));
    until("copies", || c.e.transfers().is_empty()).await;
    assert!(out.path().join("Folder/Sub/f1 (2).bin").exists());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn everything_comes_back_without_the_list() {
    let w = world();
    let a = pc(&w.fake, &w.key);
    let (p, one) = w.file("one.bin", 5 * BLOCK_PLAIN);
    let (q, two) = w.file("two.txt", 1000);
    let deep = a.e.new_folder(Id::ROOT, "Deep").unwrap();
    let deeper = a.e.new_folder(deep, &"long ".repeat(45)).unwrap();
    let mut at = deeper;
    for _ in 0..4 {
        at = a.e.new_folder(at, &"long ".repeat(45)).unwrap();
    }
    a.e.add_path(deep, &p);
    a.e.add_path(at, &q);
    a.e.go_up.notify_waiters();
    a.all_up().await;
    a.e.publish().await.unwrap();
    a.e.stop(Duration::ZERO).await;
    // Both copies of the list are lost.
    let lists = a.e.st.lock().lists.clone();
    assert!(!lists.is_empty());
    w.fake.delete(&lists).await.unwrap();

    let b = pc(&w.fake, &w.key);
    until("restoring", || b.e.is_ready()).await;
    assert_eq!(b.text("Deep/one.bin").await, one);
    let long = a.e.look(|ix| ix.path(ix.all().find(|i| i.name == "two.txt").unwrap().id));
    assert!(long.len() > 1000);
    assert_eq!(b.text(&long).await, two);

    // Another recovery key sees nothing at all.
    let c = pc(&w.fake, &RecoveryKey::new_random());
    until("restoring", || c.e.is_ready()).await;
    assert!(c.paths().is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn cut_off_uploads_go_on_where_they_were() {
    let w = world();
    let (p, bytes) = w.file("big.bin", 9 * BLOCK_PLAIN + 5);
    w.fake.slow.store(60, Relaxed);
    w.fake.speed.store(8 << 20, Relaxed);
    let mut a = pc(&w.fake, &w.key);
    until("ready", || a.e.is_ready()).await;
    a.e.add_path(Id::ROOT, &p);
    a.e.go_up.notify_waiters();
    for n in 1..4u64 {
        until("some of it", || a.e.transfers().first().is_none_or(|t| t.done >= n * 2 * BLOCK_PLAIN as u64)).await;
        a = a.restart(&w.fake, &w.key).await;
    }
    w.fake.speed.store(0, Relaxed);
    a.all_up().await;
    assert_eq!(a.text("big.bin").await, bytes);
    // Little was sent twice: at most what was under way each time.
    let sent = w.fake.sent.load(Relaxed);
    assert!(sent < bytes.len() as u64 + 3 * 5 * BLOCK_PLAIN as u64, "{} blocks for 10", sent / BLOCK_PLAIN as u64);

    // Telegram forgot what was sent: it's sent again.
    let (q, more) = w.file("more.bin", 4 * BLOCK_PLAIN);
    w.fake.forget.store(2, Relaxed);
    a.e.add_path(Id::ROOT, &q);
    a.e.go_up.notify_waiters();
    until("adding", || a.e.look(|ix| ix.find("more.bin").is_some())).await;
    a.all_up().await;
    assert_eq!(a.text("more.bin").await, more);
}

/// How far it is counts what's done already, also after a restart.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn progress_is_that_of_all_that_was_asked_for() {
    let w = world();
    w.fake.slow.store(40, Relaxed);
    let mut a = pc(&w.fake, &w.key);
    until("ready", || a.e.is_ready()).await;
    let size = 3 * BLOCK_PLAIN;
    for n in 0..30 {
        a.e.add_path(Id::ROOT, &w.file(&format!("{n}.bin"), size).0);
    }
    a.e.go_up.notify_waiters();
    until("some of them", || a.e.batch().0 >= 8).await;
    let all = |e: &Engine| (e.transfers().len(), e.batch());
    a = a.restart(&w.fake, &w.key).await;
    let (left, (n, bytes)) = all(&a.e);
    assert!(n >= 8 && left + n as usize == 30 && bytes == n as u64 * size as u64, "{left} left, {n} done, {bytes} bytes");
    // An older version didn't count them.
    assert_eq!(a.e.st.lock().guess_batch(), (n, bytes));
    w.fake.slow.store(0, Relaxed);
    a.all_up().await;
    assert_eq!(a.e.batch(), (0, 0));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_lost_connection_only_delays() {
    let w = world();
    let (p, bytes) = w.file("x.bin", 6 * BLOCK_PLAIN);
    w.fake.slow.store(20, Relaxed);
    let a = pc(&w.fake, &w.key);
    until("ready", || a.e.is_ready()).await;
    w.fake.offline.store(true, Relaxed);
    a.e.add_path(Id::ROOT, &p);
    a.e.go_up.notify_waiters();
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert!(a.e.remote.status().borrow().offline);
    // What isn't up yet can be read all the same.
    assert_eq!(a.text("x.bin").await, bytes);
    w.fake.offline.store(false, Relaxed);
    a.all_up().await;
    without(&[&p]);
    // And someone waiting for a file isn't left waiting for ever.
    w.fake.offline.store(true, Relaxed);
    let id = a.e.look(|ix| ix.find("x.bin")).unwrap();
    a.e.free_space(&[id]);
    let t = Instant::now();
    assert!(a.e.read(id, 0, 10, Duration::from_millis(300)).await.is_err());
    assert!(t.elapsed() < Duration::from_secs(3));
    w.fake.offline.store(false, Relaxed);
    assert_eq!(a.text("x.bin").await, bytes);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_file_that_changes_meanwhile_goes_up_as_it_is_in_the_end() {
    let w = world();
    let (p, _) = w.file("x.bin", 8 * BLOCK_PLAIN);
    w.fake.slow.store(60, Relaxed);
    w.fake.speed.store(6 << 20, Relaxed);
    let a = pc(&w.fake, &w.key);
    until("ready", || a.e.is_ready()).await;
    a.e.add_path(Id::ROOT, &p);
    a.e.go_up.notify_waiters();
    until("a part", || a.e.transfers().first().is_some_and(|t| t.part >= 2)).await;
    let new = noise(5 * BLOCK_PLAIN + 9);
    std::fs::write(&p, &new).unwrap();
    w.fake.speed.store(0, Relaxed);
    a.all_up().await;
    assert_eq!(a.text("x.bin").await, new);
    a.e.publish().await.unwrap();
    let b = pc(&w.fake, &w.key);
    until("restoring", || b.e.is_ready()).await;
    assert_eq!(b.text("x.bin").await, new);
    // Only what's needed is left: two parts and the list.
    assert_eq!(w.fake.count(), 3);

    // One that's gone says so, and works again when it's back.
    let (q, other) = w.file("y.bin", 100);
    a.e.pause(true);
    a.e.add_path(Id::ROOT, &q);
    std::fs::rename(&q, q.with_extension("away")).unwrap();
    a.e.pause(false);
    until("failing", || matches!(a.e.transfers().first().map(|t| t.state.clone()), Some(Going2::Failed(_)))).await;
    std::fs::rename(q.with_extension("away"), &q).unwrap();
    a.e.retry(a.e.look(|ix| ix.find("y.bin")).unwrap());
    a.all_up().await;
    a.e.free_space(&[a.e.look(|ix| ix.find("y.bin")).unwrap()]);
    assert_eq!(a.text("y.bin").await, other);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn trash_can_be_undone_until_its_emptied() {
    let w = world();
    let a = pc(&w.fake, &w.key);
    let (_, one) = w.file("D/one", 2000);
    w.file("D/two", 4 * BLOCK_PLAIN);
    a.e.add_path(Id::ROOT, &w.files.path().join("D"));
    a.e.go_up.notify_waiters();
    a.all_up().await;
    a.e.publish().await.unwrap();
    let before = w.fake.count();
    let d = a.e.look(|ix| ix.find("D")).unwrap();
    a.e.trash(&[d]);
    assert!(a.paths().is_empty());
    a.e.new_folder(Id::ROOT, "D").unwrap();
    a.e.restore_items(&[d]);
    assert_eq!(a.paths(), ["D", "D (2)", "D (2)/one", "D (2)/two"]);
    assert_eq!(a.text("D (2)/one").await, one);
    a.e.publish().await.unwrap();
    // The list before the last stays as a spare.
    assert_eq!(w.fake.count(), before + 1);
    a.e.trash(&[d]);
    a.e.empty_trash();
    a.e.publish().await.unwrap();
    assert_eq!(w.fake.count(), 2, "only two lists are left");
    let b = pc(&w.fake, &w.key);
    until("restoring", || b.e.is_ready()).await;
    assert_eq!(b.paths(), ["D"]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn two_computers_take_turns() {
    let w = world();
    let a = pc(&w.fake, &w.key);
    let (p, first) = w.file("a.txt", 3000);
    a.e.add_path(Id::ROOT, &p);
    a.e.go_up.notify_waiters();
    a.all_up().await;
    a.e.publish().await.unwrap();

    let b = pc(&w.fake, &w.key);
    until("restoring", || b.e.is_ready()).await;
    let (q, second) = w.file("b.txt", 3000);
    b.e.add_path(Id::ROOT, &q);
    b.e.go_up.notify_waiters();
    b.all_up().await;
    b.e.rename(b.e.look(|ix| ix.find("a.txt")).unwrap(), "renamed.txt");
    // B's list never makes it, but the label of its file does.
    a.e.new_folder(Id::ROOT, "from A");
    a.e.publish().await.unwrap();
    b.e.publish().await.unwrap();
    a.e.new_folder(Id::ROOT, "again");
    a.e.publish().await.unwrap();
    assert_eq!(a.paths(), ["again", "b.txt", "from A", "renamed.txt"]);
    assert_eq!(a.text("b.txt").await, second);
    assert_eq!(a.text("renamed.txt").await, first);
    assert!(a.e.verify(|_, _| {}).await.unwrap().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn news_from_another_computer_arrives_without_saving_anything() {
    let w = world();
    let a = pc(&w.fake, &w.key);
    until("starting", || a.e.is_ready()).await;
    let (p, _) = w.file("a.txt", 3000);
    a.e.add_path(Id::ROOT, &p);
    a.e.go_up.notify_waiters();
    a.all_up().await;
    a.e.publish().await.unwrap();
    let b = pc(&w.fake, &w.key);
    until("restoring", || b.e.is_ready()).await;
    b.e.rename(b.e.look(|ix| ix.find("a.txt")).unwrap(), "renamed.txt");
    b.e.new_folder(Id::ROOT, "from B");
    b.e.publish().await.unwrap();
    a.e.look_for_news().await.unwrap();
    assert_eq!(a.paths(), ["from B", "renamed.txt"]);
    // Nothing new the second time.
    a.e.look_for_news().await.unwrap();
    assert_eq!(a.paths(), ["from B", "renamed.txt"]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn writing_through_the_folder() {
    let w = world();
    let a = pc(&w.fake, &w.key);
    let (id, f) = a.e.create(Id::ROOT, "doc.txt").unwrap();
    f.write(0, b"hello").unwrap();
    assert_eq!(a.e.size(id), 5);
    assert_eq!(a.e.read(id, 1, 99, Duration::ZERO).await.unwrap(), b"ello");
    a.e.close_work(id);
    until("closing", || a.e.work(id).is_none()).await;
    a.all_up().await;
    let first = a.e.content(id).unwrap();
    assert!(first.is_up());

    // A change in the middle of a larger file.
    let (p, mut bytes) = w.file("big", 5 * BLOCK_PLAIN);
    a.e.add_path(Id::ROOT, &p);
    a.e.go_up.notify_waiters();
    a.all_up().await;
    let big = a.e.look(|ix| ix.find("big")).unwrap();
    let f = a.e.open_work(big, false, Duration::from_secs(9)).await.unwrap();
    f.write(700_000, b"changed").unwrap();
    bytes[700_000..700_007].copy_from_slice(b"changed");
    a.e.close_work(big);
    until("closing", || a.e.work(big).is_none()).await;
    a.all_up().await;
    a.e.free_space(&[big]);
    assert_eq!(a.text("big").await, bytes);

    // Opened for writing, but nothing written: nothing is sent.
    let same = a.e.content(big).unwrap();
    a.e.open_work(big, false, Duration::from_secs(9)).await.unwrap();
    a.e.close_work(big);
    until("closing", || a.e.work(big).is_none()).await;
    assert_eq!(a.e.content(big).unwrap(), same);

    // Saved the careful way: a new file takes the old one's place.
    let (tmp, f) = a.e.create(Id::ROOT, ".doc.txt.tmp").unwrap();
    f.write(0, b"hello again").unwrap();
    a.e.close_work(tmp);
    assert!(a.e.replace(tmp, id));
    assert_eq!(a.paths(), ["big", "doc.txt"]);
    assert_eq!(a.text("doc.txt").await, b"hello again");
    a.all_up().await;
    a.e.free_space(&[id]);
    assert_eq!(a.text("doc.txt").await, b"hello again");
    a.e.publish().await.unwrap();
    let b = pc(&w.fake, &w.key);
    until("restoring", || b.e.is_ready()).await;
    assert_eq!(b.text("doc.txt").await, b"hello again");
    assert_eq!(b.text("big").await, bytes);
    assert_eq!(w.fake.count(), 1 + 2 + 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn what_was_written_survives_a_crash() {
    let w = world();
    let dir = crate::test_dir();
    {
        let e = engine(dir.path(), &w.fake, &w.key);
        let (_, f) = e.create(Id::ROOT, "half.txt").unwrap();
        f.write(0, b"as far as it got").unwrap();
        // No goodbye.
    }
    let e = engine(dir.path(), &w.fake, &w.key);
    e.start();
    let a = Pc { dir, e };
    a.all_up().await;
    assert_eq!(a.text("half.txt").await, b"as far as it got");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_cache_stays_within_its_limit() {
    let w = world();
    let a = pc(&w.fake, &w.key);
    let mut all = vec![];
    for n in 0..5 {
        all.push(w.file(&format!("f{n}"), 4 * BLOCK_PLAIN));
        a.e.add_path(Id::ROOT, &all[n].0);
    }
    a.e.go_up.notify_waiters();
    a.all_up().await;
    all.iter().for_each(|f| without(&[&f.0]));
    let ids: Vec<Id> = (0..5).map(|n| a.e.look(|ix| ix.find(&format!("f{n}"))).unwrap()).collect();
    a.e.set_keep(&ids[..1], true);
    until("keeping", || a.e.transfers().is_empty()).await;
    for n in 1..5 {
        a.text(&format!("f{n}")).await;
    }
    let one = 4 * BLOCK_PLAIN as u64;
    assert!(a.e.cache_size() >= 5 * one);
    a.e.trim_cache(5 * one / 2);
    assert!(a.e.cache_size() <= 5 * one / 2 + 8192);
    let m = a.e.marks(&ids);
    assert!(m[0].here && m[0].keep && m.iter().filter(|m| m.here).count() == 2, "{m:?}");
    for (n, f) in all.iter().enumerate() {
        assert_eq!(a.text(&format!("f{n}")).await, f.1);
    }

    // A file larger than the cache, while it's being read.
    let (p, bytes) = w.file("huge", 400 * BLOCK_PLAIN);
    a.e.add_path(Id::ROOT, &p);
    a.e.go_up.notify_waiters();
    a.all_up().await;
    without(&[&p]);
    let id = a.e.look(|ix| ix.find("huge")).unwrap();
    let c = a.e.content(id).unwrap();
    let hold = a.e.cache.get(c.sid, c.size).unwrap();
    for b in 0..400u64 {
        let at = b * BLOCK_PLAIN as u64;
        assert_eq!(a.e.read(id, at, BLOCK_PLAIN, Duration::from_secs(5)).await.unwrap(), bytes[at as usize..][..BLOCK_PLAIN]);
        if b % 100 == 99 {
            a.e.trim_cache(150 * BLOCK_PLAIN as u64);
            assert!(a.e.cache_size() <= 160 * BLOCK_PLAIN as u64, "{}", a.e.cache_size() / BLOCK_PLAIN as u64);
        }
    }
    drop(hold);
    assert_eq!(a.text("huge").await, bytes);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn damaged_parts_are_never_handed_out() {
    let w = world();
    let a = pc(&w.fake, &w.key);
    let (p, _) = w.file("x", 2 * BLOCK_PLAIN);
    a.e.add_path(Id::ROOT, &p);
    a.e.go_up.notify_waiters();
    a.all_up().await;
    without(&[&p]);
    let id = a.e.look(|ix| ix.find("x")).unwrap();
    let c = a.e.content(id).unwrap();
    let doc = w.fake.doc_path(c.parts[0].msg);
    let f = std::fs::File::options().read(true).write(true).open(&doc).unwrap();
    // Turned round, as any fixed value may be the one that's there already.
    let mut b = [0];
    f.read_exact_at(&mut b, 600_000).unwrap();
    f.write_all_at(&[!b[0]], 600_000).unwrap();
    assert!(a.e.read(id, 0, 100, Duration::from_secs(1)).await.is_ok());
    assert!(a.e.read(id, BLOCK_PLAIN as u64, 100, Duration::from_secs(1)).await.is_err());
    a.e.save_copies(&[id], w.files.path());
    until("failing", || matches!(a.e.transfers().first().map(|t| t.state.clone()), Some(Going2::Failed(_)))).await;
    a.e.drop_get(match a.e.transfers()[0].kind {
        Way::Copy(n) => n,
        _ => panic!(),
    });
    assert!(a.e.transfers().is_empty() && !w.files.path().join(".x (2).teleshelf").exists());
    // And a part that's gone is noticed.
    w.fake.delete(&[c.parts[0].msg]).await.unwrap();
    assert_eq!(a.e.verify(|_, _| {}).await.unwrap(), [id]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn previews_travel_with_the_file() {
    let w = world();
    let a = pc(&w.fake, &w.key);
    let p = w.files.path().join("photo.png");
    image::RgbImage::from_fn(900, 600, |x, y| image::Rgb([x as u8, y as u8, 90])).save(&p).unwrap();
    a.e.add_path(Id::ROOT, &p);
    a.e.go_up.notify_waiters();
    a.all_up().await;
    a.e.publish().await.unwrap();
    let b = pc(&w.fake, &w.key);
    until("restoring", || b.e.is_ready()).await;
    let id = b.e.look(|ix| ix.find("photo.png")).unwrap();
    let before = w.fake.given.load(Relaxed);
    let t = b.e.thumb(id).await.unwrap();
    assert!(image::load_from_memory(&t).unwrap().width() == 400);
    assert!(w.fake.given.load(Relaxed) - before < 110_000);
    assert_eq!(b.e.content(id).unwrap().facts.width, 900);
}

#[tokio::test(flavor = "multi_thread")]
async fn parts_downloaded_by_hand_can_be_unlocked() {
    let w = world();
    let (big, bytes) = w.file("holiday film.mkv", 7 * BLOCK_PLAIN + 1234);
    let (small, words) = w.file("letter.txt", 900);
    let a = pc(&w.fake, &w.key);
    let f = a.e.new_folder(Id::ROOT, "2024").unwrap();
    a.e.add_paths(f, vec![big, small]);
    until("both to be there", || a.e.look(|ix| ix.find("2024/letter.txt").is_some())).await;
    a.all_up().await;
    // As they'd lie in the download folder: any names, and other things too.
    let down = crate::test_dir();
    let mut parts = vec![];
    for (n, id) in w.fake.ids().into_iter().enumerate() {
        let to = down.path().join(format!("download ({n})"));
        if std::fs::copy(w.fake.doc_path(id), &to).is_ok() {
            parts.push(to);
        }
    }
    let strange = down.path().join("cat.jpg");
    std::fs::write(&strange, noise(40_000)).unwrap();
    parts.push(strange);
    let out = crate::test_dir();
    let r = crate::parts::unlock(&parts, &w.key, out.path()).unwrap();
    assert_eq!((r.files.len(), r.missing.len(), r.damaged.len()), (2, 0, 0), "{r:?}");
    assert!(r.foreign >= 1);
    assert_eq!(std::fs::read(out.path().join("2024/holiday film.mkv")).unwrap(), bytes);
    assert_eq!(std::fs::read(out.path().join("2024/letter.txt")).unwrap(), words);
    // A second time doesn't write over the first.
    assert_eq!(crate::parts::unlock(&parts, &w.key, out.path()).unwrap().files.len(), 2);
    assert!(out.path().join("2024/letter (2).txt").exists());
    // Another key opens nothing.
    let r = crate::parts::unlock(&parts, &RecoveryKey::new_random(), out.path()).unwrap();
    assert_eq!((r.files.len(), r.foreign), (0, parts.len()));
    // One part gone: said, not made up.
    let of_film: Vec<PathBuf> = parts.iter().filter(|p| std::fs::metadata(p).unwrap().len() > 2 * BLOCK_PLAIN as u64).cloned().collect();
    let r = crate::parts::unlock(&of_film[1..], &w.key, out.path()).unwrap();
    assert!(r.files.is_empty());
    assert_eq!(r.missing[0].0, "2024/holiday film.mkv");
}

#[tokio::test(flavor = "multi_thread")]
async fn files_can_be_opened_right_after_the_start() {
    let w = world();
    let (p, bytes) = w.file("x.bin", 2 * BLOCK_PLAIN);
    let a = pc(&w.fake, &w.key);
    a.e.add_path(Id::ROOT, &p);
    until("ready", || a.e.is_ready()).await;
    a.e.go_up.notify_waiters();
    a.all_up().await;
    without(&[&p]);
    let id = a.e.look(|ix| ix.find("x.bin")).unwrap();
    a.e.free_space(&[id]);
    // Next morning, and the connection takes its time.
    let morning = Fake::new(w.fake.doc_path(0).parent().unwrap().into());
    morning.slow.store(500, Relaxed);
    let a = a.restart(&morning, &w.key).await;
    assert!(!*a.e.joined.borrow());
    let t = Instant::now();
    assert!(matches!(a.e.read(id, 0, 10, Duration::from_millis(100)).await, Err(ReadError::Offline)));
    assert!(t.elapsed() < Duration::from_millis(450));
    assert_eq!(a.text("x.bin").await, bytes);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_backed_up_folder_stays_up_to_date() {
    let w = world();
    let root = w.files.path().join("Work");
    std::fs::create_dir_all(root.join("a/b")).unwrap();
    // Written a while ago, unless told otherwise.
    let put = |rel: &str, data: &[u8], ago: u64| {
        let p = root.join(rel);
        std::fs::write(&p, data).unwrap();
        std::fs::File::options().write(true).open(&p).unwrap().set_modified(std::time::SystemTime::now() - Duration::from_secs(ago)).unwrap();
    };
    let (one, two) = (noise(700_000), noise(40_000));
    put("one.bin", &one, 500);
    put("a/b/two.bin", &two, 400);
    put("fresh.bin", b"being written", 0);
    put("big.crdownload", b"half", 300);
    // Windows only lets everybody make links of this older kind.
    #[cfg(windows)]
    assert!(std::process::Command::new("cmd").args(["/c", "mklink", "/J"]).args([root.join("round"), root.clone()].map(|p| p.to_string_lossy().replace('/', "\\"))).output().unwrap().status.success());
    #[cfg(unix)]
    std::os::unix::fs::symlink(&root, root.join("round")).unwrap();
    let pc = pc(&w.fake, &w.key);
    until("ready", || pc.e.is_ready()).await;
    // One of them was sent by hand before.
    pc.e.add_paths(Id::ROOT, vec![root.join("a/b/two.bin")]);
    until("the first one", || pc.e.look(|ix| ix.find("two.bin").and_then(|i| ix.get(i)).is_some_and(|i| i.is_up()))).await;
    let posted = w.fake.ids().len();

    put("fresh.bin", b"being written", 0);
    pc.e.add_backup(&root, None).unwrap();
    assert!(pc.e.add_backup(&root, None).is_err(), "twice");
    assert!(pc.e.add_backup(&root.join("a"), None).is_err(), "inside");
    assert!(pc.e.add_backup(Path::new("/"), None).is_err());
    let look = async |pc: &Pc| {
        let e = pc.e.clone();
        tokio::task::spawn_blocking(move || e.look_at_backups()).await.unwrap()
    };
    assert!(look(&pc).await, "the fresh one is for later");
    pc.all_up().await;
    assert_eq!(pc.paths(), ["Work", "Work/one.bin", "two.bin"]);
    assert_eq!(pc.text("Work/one.bin").await, one);
    assert!(w.fake.ids().len() > posted);

    // Changed: the same file with new content. Deleted here: stays there.
    let new = noise(900_000);
    put("one.bin", &new, 100);
    put("fresh.bin", b"finished", 50);
    look(&pc).await;
    pc.all_up().await;
    assert_eq!(pc.paths(), ["Work", "Work/fresh.bin", "Work/one.bin", "two.bin"]);
    assert_eq!(pc.text("Work/one.bin").await, new);
    std::fs::remove_file(root.join("fresh.bin")).unwrap();
    look(&pc).await;
    assert!(pc.paths().contains(&"Work/fresh.bin".to_string()));

    // Thrown away on the shelf: doesn't come back by itself.
    let id = pc.e.look(|ix| ix.find("Work/one.bin")).unwrap();
    pc.e.trash(&[id]);
    look(&pc).await;
    assert!(pc.e.transfers().is_empty());
    assert!(!pc.paths().contains(&"Work/one.bin".to_string()));

    // Remembered after a restart.
    let pc = pc.restart(&w.fake, &w.key).await;
    until("ready again", || pc.e.is_ready()).await;
    put("a/three.bin", b"three", 60);
    look(&pc).await;
    pc.all_up().await;
    assert_eq!(pc.paths(), ["Work", "Work/a", "Work/a/three.bin", "Work/fresh.bin", "two.bin"]);
    assert_eq!(pc.e.backups()[0].files, 3);

    // Another version was made on the shelf: neither is lost.
    let id = pc.e.look(|ix| ix.find("Work/a/three.bin")).unwrap();
    pc.e.set_modified(id, 1_000_000);
    put("a/three.bin", b"three, longer", 30);
    look(&pc).await;
    pc.all_up().await;
    assert_eq!(pc.paths().iter().filter(|p| p.starts_with("Work/a/three")).count(), 2);

    pc.e.stop_backup(&crate::os::real(&root).unwrap());
    put("four.bin", b"four", 60);
    look(&pc).await;
    assert!(pc.e.transfers().is_empty() && pc.e.backups().is_empty());
    assert!(root.join("one.bin").exists());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn whats_hidden_travels_but_isnt_shown() {
    let w = world();
    let a = pc(&w.fake, &w.key);
    let (p, _) = w.file("Photos/a.jpg", 900_000);
    let (q, _) = w.file("Photos/b.jpg", 1000);
    std::fs::copy(&q, w.files.path().join("Photos/c.jpg")).unwrap();
    a.e.add_paths(Id::ROOT, vec![p.parent().unwrap().into()]);
    until("adding", || a.e.look(|ix| ix.all().count()) == 4).await;
    a.all_up().await;
    let id = |pc: &Pc, p: &str| pc.e.look(|ix| ix.find(p)).unwrap();
    let (f, g) = (id(&a, "Photos/a.jpg"), id(&a, "Photos/b.jpg"));
    // The same picture twice.
    let t = a.e.twins();
    assert!(t.len() == 1 && t[0].len() == 2 && t[0].contains(&g), "{t:?}");

    let album = a.e.new_album("Summer").unwrap();
    a.e.add_to_album(album, &[f, g]);
    a.e.add_to_album(album, &[f]);
    a.e.set_pinned(f, true);
    let back = a.e.set_background(Some(&noise(5000))).unwrap();
    a.e.set_face(Some(&noise(2000))).unwrap();
    a.e.set_face(None);
    assert_eq!(a.e.face(), None);
    let face = a.e.set_face(Some(&noise(2000))).unwrap();
    let sid = a.e.content(f).unwrap().sid;
    let small = a.dir.path().join("small");
    std::fs::write(&small, noise(700_000)).unwrap();
    let small = a.e.add_own(&format!("{}-{}.mp4", f.hex(), sid.hex()), &small).unwrap();
    assert_eq!(a.e.small_of(f), Some(small));
    a.all_up().await;
    a.e.publish_now().await.unwrap();
    assert_eq!(a.e.look(|ix| (ix.all().count(), ix.every().count())), (4, 10));
    assert_eq!(a.paths().len(), 4);

    // Another computer has it all, and nothing in odd places.
    let b = pc(&w.fake, &w.key);
    until("the list", || b.e.is_ready()).await;
    assert_eq!(b.paths(), a.paths());
    let l = b.e.albums();
    assert!(l.len() == 1 && l[0].name == "Summer" && l[0].files.len() == 2);
    assert!(b.e.look(|ix| ix.get(f).unwrap().pinned));
    assert_eq!((b.e.small_of(f), b.e.background(), b.e.face()), (Some(small), Some(back), Some(face)));
    assert_eq!(b.e.read(small, 0, 10, Duration::from_secs(5)).await.unwrap().len(), 10);
    // Clearing the cache knows them.
    b.e.trim_cache(u64::MAX);
    assert!(b.e.here(small).0 > 0);

    // In the trash it's not in the album, but it can come back.
    b.e.trash(&[f]);
    b.e.clear_own();
    assert_eq!(b.e.albums()[0].files, [g]);
    b.e.restore_items(&[f]);
    assert_eq!(b.e.albums()[0].files.len(), 2);
    b.e.take_from_album(album, &[g]);
    assert_eq!(b.e.albums()[0].files, [f]);

    // Without the list, from the labels alone: what's ours isn't put among
    // the person's files.
    a.e.stop(Duration::ZERO).await;
    b.e.stop(Duration::ZERO).await;
    let msgs = w.fake.count();
    w.fake.delete(&b.e.list_messages()).await.unwrap();
    w.fake.delete(&a.e.list_messages()).await.unwrap();
    assert!(w.fake.count() < msgs);
    let c = pc(&w.fake, &w.key);
    until("the labels", || c.e.is_ready()).await;
    assert_eq!(c.paths(), a.paths());
    assert_eq!((c.e.small_of(f), c.e.background(), c.e.face()), (Some(small), Some(back), Some(face)));

    // It goes when the file goes, and its messages with it.
    c.e.purge(&[f]);
    c.e.clear_own();
    assert!(c.e.look(|ix| ix.get(small).is_none()));
    c.e.publish_now().await.unwrap();
    assert!(c.e.look(|ix| ix.get(back).is_some()));
    // b, c, the background, the person's picture and the list.
    assert_eq!(w.fake.count(), 5);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn whats_safe_to_delete_is_told_for_sure() {
    let w = world();
    let a = pc(&w.fake, &w.key);
    let mut all = vec![];
    for (i, size) in [0, 10, 3 * BLOCK_PLAIN, 7 * BLOCK_PLAIN + 5, 2_000_000].into_iter().enumerate() {
        all.push(w.file(&format!("In/f{i}"), size).0);
    }
    a.e.add_paths(Id::ROOT, vec![w.files.path().join("In")]);
    until("adding", || a.e.look(|ix| ix.all().count()) == 6).await;
    a.all_up().await;
    let go = || a.e.clone().check_folder(w.files.path().into(), |_| {});
    let names = |l: &[(PathBuf, u64)]| l.iter().map(|x| x.0.file_name().unwrap().to_string_lossy().into_owned()).collect::<Vec<_>>();
    let r = go().await.unwrap();
    assert_eq!((r.safe.len(), r.missing.len(), r.broken.len()), (5, 0, 0));
    assert!(r.loaded > 0 && r.loaded <= 20 << 20);

    // Never added, and changed by one byte without looking any different.
    w.file("other", 10);
    let when = std::fs::metadata(&all[4]).unwrap().modified().unwrap();
    let f = std::fs::File::options().write(true).open(&all[4]).unwrap();
    f.write_all_at(&[!std::fs::read(&all[4]).unwrap()[1_999_999]], 1_999_999).unwrap();
    f.set_modified(when).unwrap();
    // A part that's gone from the channel, one that's damaged.
    let msg = |n: usize, p: usize| a.e.look(|ix| ix.get(ix.find(&format!("In/f{n}")).unwrap()).unwrap().content.clone()).unwrap().parts[p].msg;
    w.fake.delete(&[msg(2, 0)]).await.unwrap();
    let doc = std::fs::File::options().write(true).open(w.fake.doc_path(msg(3, 1))).unwrap();
    for b in 0..3 {
        doc.write_all_at(&noise(4096), b * crate::crypto::BLOCK as u64 + 8192).unwrap();
    }
    let r = go().await.unwrap();
    assert_eq!(names(&r.missing), ["f4", "other"]);
    assert_eq!(names(&r.broken), ["f2", "f3"]);
    assert_eq!(r.safe.iter().map(|f| f.path.clone()).collect::<Vec<_>>(), all[..2]);

    // Changed after the check: left alone.
    std::fs::write(&all[1], b"new").unwrap();
    assert_eq!(a.e.trash_here(&r.safe[1..]).0, 0);
    assert!(all[1].exists());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn large_videos_get_a_small_version() {
    let w = world();
    let a = pc(&w.fake, &w.key);
    let v = w.files.path().join("film.mp4");
    // Noise doesn't get small when it's packed, so it's large enough.
    let made = std::process::Command::new("ffmpeg").args(["-v", "error", "-f", "lavfi", "-i", "nullsrc=s=1920x1080:r=60:d=3,geq=random(1)*255:128:128", "-c:v", "libx264", "-preset", "ultrafast", "-crf", "20", "-pix_fmt", "yuv420p"]).arg(&v).status();
    if !made.is_ok_and(|s| s.success()) {
        return;
    }
    a.e.add_paths(Id::ROOT, vec![v.clone()]);
    until("the film", || a.e.look(|ix| ix.find("film.mp4").is_some_and(|i| ix.get(i).unwrap().is_up()))).await;
    let id = a.e.look(|ix| ix.find("film.mp4")).unwrap();
    until("the small one", || a.e.small_of(id).is_some()).await;
    a.all_up().await;
    let s = a.e.small_of(id).unwrap();
    let c = a.e.content(s).unwrap();
    assert_eq!((c.facts.width, c.facts.height), (1280, 720));
    assert!(c.size * 2 < std::fs::metadata(&v).unwrap().len());
    assert_eq!(a.e.small_left(), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_spare_channel_is_a_whole_shelf() {
    let w = world();
    let a = pc(&w.fake, &w.key);
    for i in 0..120 {
        w.file(&format!("In/f{i:03}"), 1000 + i);
    }
    let (_, big) = w.file("In/big", 7 * BLOCK_PLAIN + 5);
    a.e.add_paths(Id::ROOT, vec![w.files.path().join("In")]);
    until("adding", || a.e.look(|ix| ix.all().count()) == 122).await;
    a.all_up().await;
    a.e.set_spare(Some((2, "Spare".into())));
    let whole = |pc: &Pc| pc.e.spare_state().is_some_and(|s| s.whole > 0 && s.there == s.of);
    until("the copies", || whole(&a)).await;
    let s = a.e.spare_state().unwrap();
    assert_eq!((s.there, s.of, s.problem), (123, 123, None));
    let there = w.fake.spare();
    assert_eq!(there.count(), 124);

    // Like that, on an empty computer.
    let b = pc(&there, &w.key);
    until("the spare as a shelf", || b.e.is_ready()).await;
    assert_eq!(b.paths(), a.paths());
    assert_eq!(b.text("In/big").await, big);
    b.e.stop(Duration::ZERO).await;

    // A second computer of the main channel doesn't copy it all again.
    a.e.publish_now().await.unwrap();
    let c = pc(&w.fake, &w.key);
    until("the list", || c.e.is_ready()).await;
    c.e.set_spare(Some((2, "Spare".into())));
    until("its own idea of the copies", || whole(&c)).await;
    assert!(there.count() <= 125, "{}", there.count());
    c.e.stop(Duration::ZERO).await;

    // The main channel is lost, just after something was added: one that's
    // still here, one that isn't.
    let a = a.restart(&w.fake, &w.key).await;
    until("ready", || a.e.is_ready()).await;
    a.e.pause(true);
    let (_, late) = w.file("late", 5000);
    a.e.add_path(Id::ROOT, &w.files.path().join("late"));
    let gone = a.e.look(|ix| ix.find("In/f000")).unwrap();
    let kept = a.e.look(|ix| ix.find("In/f001")).unwrap();
    a.e.read(kept, 0, 10, Duration::from_secs(5)).await.unwrap();
    let mut m = a.e.copies();
    for id in [gone, kept] {
        m.remove(&a.e.content(id).unwrap().parts[0].msg);
    }
    a.e.keep_copies(&m);
    // Of one the original is still where it was, of the other it isn't.
    without(&[&w.files.path().join("In/f000")]);
    let (channel, title, lost) = a.e.move_to_spare().await.unwrap();
    assert_eq!((channel, title.as_str(), lost), (2, "Spare", 1));
    let a = a.restart(&there, &w.key).await;
    until("ready there", || a.e.is_ready()).await;
    a.all_up().await;
    assert_eq!(a.text("In/big").await, big);
    assert_eq!(a.text("late").await, late);
    assert_eq!(a.text("In/f001").await.len(), 1001);
    assert_eq!(a.e.verify(|_, _| {}).await.unwrap(), [gone]);
    assert!(a.e.spare_state().is_none());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn originals_are_used_as_long_as_they_are_the_same() {
    let w = world();
    let a = pc(&w.fake, &w.key);
    let mut all = vec![];
    for n in 0..4 {
        all.push(w.file(&format!("Study/A1/f{n}"), 900_000 + n));
    }
    a.e.add_paths(Id::ROOT, vec![w.files.path().join("Study")]);
    until("adding", || a.e.look(|ix| ix.all().count()) == 6).await;
    a.all_up().await;
    let id = |a: &Pc, n: usize| a.e.look(|ix| ix.find(&format!("Study/A1/f{n}"))).unwrap();
    // Read where they are: nothing comes down, and nothing is kept twice.
    for (n, (_, b)) in all.iter().enumerate() {
        assert_eq!(a.text(&format!("Study/A1/f{n}")).await, *b);
        a.e.bring(id(&a, n), |_| panic!("nothing has to come")).await.unwrap();
        assert_eq!((a.e.cached(id(&a, n)), a.e.here(id(&a, n)).0), (0, b.len() as u64));
    }
    assert_eq!(a.e.down.speed(), 0);

    // One is changed, one deleted: they come from the channel, as they were.
    std::fs::write(&all[0].0, b"something else").unwrap();
    std::fs::remove_file(&all[1].0).unwrap();
    for n in [0, 1] {
        assert_eq!(a.text(&format!("Study/A1/f{n}")).await, all[n].1);
        assert!(a.e.cached(id(&a, n)) > 0);
        let sid = a.e.content(id(&a, n)).unwrap().sid;
        assert!(a.e.st.lock().index.origin(sid).is_none());
    }
    // Written to on the shelf: the original isn't touched.
    let f = a.e.open_work(id(&a, 2), false, Duration::from_secs(5)).await.unwrap();
    f.write(0, b"new").unwrap();
    assert_eq!(std::fs::read(&all[2].0).unwrap(), all[2].1);
    a.e.close_work(id(&a, 2));

    // The list knows that it opens without a download, and when it's gone.
    let mark = |n| a.e.marks(&[id(&a, n)])[0];
    assert!(mark(3).original && mark(3).here && a.e.held(&[id(&a, 3)]) == all[3].1.len() as u64);
    let away = all[3].0.with_extension("away");
    std::fs::rename(&all[3].0, &away).unwrap();
    a.e.look_near(&[id(&a, 3)]);
    assert!(!mark(3).original && !mark(3).here && a.e.held(&[id(&a, 3)]) == 0);
    std::fs::rename(&away, &all[3].0).unwrap();
    a.e.add_path(Id::ROOT, &w.files.path().join("Study"));
    assert!(mark(3).original && mark(3).here);

    // From before this was known, all but one: found beside it.
    let sid = a.e.content(id(&a, 3)).unwrap().sid;
    w.file("Study/late", 5);
    a.e.add_path(Id::ROOT, &w.files.path().join("Study/late"));
    a.e.st.lock().index.drop_origin(sid);
    let late = w.file("Study/A1/late", 50).0;
    a.e.add_path(a.e.look(|ix| ix.find("Study/A1")).unwrap(), &late);
    until("it goes up", || a.e.transfers().iter().all(|t| t.name != "late")).await;
    a.e.find_origins();
    assert_eq!(a.e.st.lock().index.origin(sid).map(|o| o.0), Some(all[3].0.clone()));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_copied_folder_can_be_kept_synced() {
    let w = world();
    let a = pc(&w.fake, &w.key);
    let old = |p: &Path| std::fs::File::options().write(true).open(p).unwrap().set_modified(std::time::SystemTime::now() - Duration::from_secs(60)).unwrap();
    for n in 0..3 {
        old(&w.file(&format!("Study/A1/f{n}"), 5000 + n).0);
    }
    let root = w.files.path().join("Study");
    let within = a.e.new_folder(Id::ROOT, "School").unwrap();
    a.e.add_paths(within, vec![root.clone()]);
    until("the note", || a.e.note.lock().is_some()).await;
    // It says that it's a copy, and of what.
    let (study, from) = a.e.note().unwrap().copied.unwrap();
    assert_eq!((from, a.e.look(|ix| ix.path(study))), (root.clone(), "School/Study".into()));
    assert_eq!(a.e.place_of(study), Some(root.clone()));
    a.all_up().await;
    assert_eq!(a.e.place_of(study), Some(root.clone()));
    let up = w.fake.count();

    // What's new later stays here, until it's synced: into the same folder.
    old(&w.file("Study/A1/new", 700).0);
    a.e.look_at_backups();
    assert_eq!(a.e.transfers().len(), 0);
    a.e.add_backup(&root, Some(study)).unwrap();
    assert!(a.e.is_synced(&root.join("A1")) && a.e.add_backup(w.files.path().join("Study").parent().unwrap(), Some(study)).is_err());
    until("the new one", || a.e.look(|ix| ix.find("School/Study/A1/new").is_some())).await;
    a.all_up().await;
    assert_eq!(w.fake.count(), up + 1);
    assert_eq!(a.paths().len(), 7);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn where_someone_stopped_and_what_was_pasted_stay() {
    let w = world();
    let a = pc(&w.fake, &w.key);
    let id = a.e.add_bytes(Id::ROOT, "Shot.png", b"one").unwrap();
    let two = a.e.add_bytes(Id::ROOT, "Shot.png", b"two two").unwrap();
    until("both are up", || a.e.marks(&[id, two]).iter().all(|m| m.up)).await;
    assert_eq!((a.text("Shot.png").await, a.text("Shot (2).png").await), (b"one".to_vec(), b"two two".to_vec()));
    assert_eq!(a.e.whole(two).await.unwrap(), b"two two");

    let spot = || a.e.look(|ix| ix.spot(id));
    a.e.stopped_at(id, 4.0, 900.0);
    assert_eq!(spot(), None);
    a.e.stopped_at(id, 400.0, 900.0);
    assert_eq!(spot(), Some((400.0, 900.0)));
    // Kept on the disk, and gone once it was watched to the end.
    assert_eq!(crate::index::Index::open(&a.e.dir.join("shelf.db")).unwrap().spot(id), Some((400.0, 900.0)));
    a.e.stopped_at(id, 890.0, 900.0);
    assert_eq!(spot(), None);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn synced_folders_have_their_own_times() {
    let w = world();
    let root = w.files.path().join("Saves");
    let put = |name: &str, data: &[u8], ago: u64| {
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join(name), data).unwrap();
        std::fs::File::options().write(true).open(root.join(name)).unwrap().set_modified(std::time::SystemTime::now() - Duration::from_secs(ago)).unwrap();
    };
    put("one.sav", b"one", 500);
    let a = pc(&w.fake, &w.key);
    until("ready", || a.e.is_ready()).await;
    a.e.add_backup(&root, None).unwrap();
    let path = a.e.backups()[0].path.clone();
    let look = async |pc: &Pc| {
        let e = pc.e.clone();
        tokio::task::spawn_blocking(move || e.look_at_backups()).await.unwrap()
    };
    look(&a).await;
    a.all_up().await;
    a.e.set_pace(&path, Pace::Daily);
    look(&a).await;

    // Not its time yet, also not after a restart.
    put("one.sav", b"one, further on", 400);
    look(&a).await;
    let a = a.restart(&w.fake, &w.key).await;
    until("ready again", || a.e.is_ready()).await;
    assert_eq!((a.e.backups()[0].pace, a.e.backups()[0].files), (Pace::Daily, 1));
    look(&a).await;
    assert_eq!(a.text("Saves/one.sav").await, b"one");

    // Asked for.
    a.e.sync_now(&path);
    look(&a).await;
    a.all_up().await;
    assert_eq!(a.text("Saves/one.sav").await, b"one, further on");
    put("one.sav", b"one, at the end", 300);
    look(&a).await;
    assert_eq!(a.text("Saves/one.sav").await, b"one, further on");

    // A day later, as if it had been off all the time.
    let at = a.e.backups()[0].last;
    a.e.day_passed(&path);
    assert!(a.e.backups()[0].last < at);
    look(&a).await;
    a.all_up().await;
    assert_eq!(a.text("Saves/one.sav").await, b"one, at the end");

    // A file that's always being written doesn't keep it busy forever.
    a.e.day_passed(&path);
    let mut n = 0;
    loop {
        put("log.txt", b"more", 0);
        if !look(&a).await {
            break;
        }
        n += 1;
        assert!(n < 40);
    }
    assert!(a.e.backups()[0].last >= at);

    a.e.set_pace(&path, Pace::Always);
    put("one.sav", b"again", 200);
    look(&a).await;
    a.all_up().await;
    assert_eq!(a.text("Saves/one.sav").await, b"again");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn files_from_other_chats_are_taken_where_they_lie() {
    let w = world();
    let a = pc(&w.fake, &w.key);
    until("ready", || a.e.is_ready()).await;
    let (p, own) = w.file("mine.bin", 5000);
    a.e.add_path(Id::ROOT, &p);
    a.all_up().await;
    // Around every edge: of blocks, pages and megabytes.
    let sizes = [1, 4096, BLOCK_PLAIN - 1, BLOCK_PLAIN, BLOCK_PLAIN + 1, 1 << 20, 5 * BLOCK_PLAIN + 333, 9 << 20];
    let sent: Vec<(String, Vec<u8>, i32)> = sizes
        .iter()
        .map(|n| {
            let (name, b) = (format!("f{n}.bin"), noise(*n));
            let m = w.fake.forward(&name, &b);
            (name, b, m)
        })
        .collect();
    let photo = w.fake.forward("", &noise(3000));
    let count = w.fake.count();
    a.e.look_for_strays();
    until("finding them", || a.e.stray_count() == 9).await;
    let l = a.e.strays();
    assert!(l[8].msg == photo && l[8].name.starts_with("Photo 2023-11-1") && l[8].name.ends_with(".jpg"), "{}", l[8].name);

    // One was deleted meanwhile, one isn't wanted.
    w.fake.delete(&[photo]).await.unwrap();
    a.e.leave_strays(&[sent[0].2]);
    let to = a.e.new_folder(Id::ROOT, "From Telegram").unwrap();
    let all: Vec<i32> = l.iter().map(|s| s.msg).filter(|m| *m != sent[0].2).collect();
    let before = w.fake.sent.load(Relaxed);
    assert_eq!(a.e.take_strays(&all, to).await.unwrap(), 7);
    assert_eq!(a.e.take_strays(&all, to).await.unwrap(), 0);
    assert_eq!((a.e.stray_count(), w.fake.sent.load(Relaxed)), (0, before));
    for (name, b, _) in &sent[1..] {
        assert!(a.text(&format!("From Telegram/{name}")).await == *b, "{name}");
    }
    assert!(a.e.verify(|_, _| {}).await.unwrap().is_empty());
    assert_eq!(w.fake.count(), count - 1);
    // Two of the same size, with no checksums, aren't the same.
    let more = [w.fake.forward("x", &noise(4096)), w.fake.forward("y", &noise(4096))];
    a.e.look_for_strays();
    until("two more", || a.e.stray_count() == 2).await;
    a.e.take_strays(&more, to).await.unwrap();
    assert!(a.e.twins().is_empty());
    // And nothing with that size counts as safe to delete here.
    let dir = crate::test_dir();
    std::fs::write(dir.path().join("f4096.bin"), &sent[1].1).unwrap();
    let r = a.e.clone().check_folder(dir.path().into(), |_| {}).await.unwrap();
    assert!(r.safe.is_empty() && r.missing.len() == 1);
    a.e.publish().await.unwrap();

    // On another computer: read from the middle, saved whole.
    let b = pc(&w.fake, &w.key);
    until("restoring", || b.e.is_ready()).await;
    assert_eq!(b.paths(), a.paths());
    let (name, bytes, _) = &sent[7];
    let id = b.e.look(|ix| ix.find(&format!("From Telegram/{name}"))).unwrap();
    assert!(b.e.is_open(id) && !b.e.is_open(b.e.look(|ix| ix.find("mine.bin")).unwrap()));
    assert_eq!(b.e.read(id, 3_000_001, 100_000, Duration::from_secs(5)).await.unwrap(), bytes[3_000_001..3_100_001]);
    let out = crate::test_dir();
    b.e.save_copies(&[id], out.path());
    until("saving", || b.e.transfers().is_empty()).await;
    assert!(std::fs::read(out.path().join(name)).unwrap() == *bytes);
    // It only knows of the one that was left.
    until("the one", || b.e.stray_count() == 1).await;
    b.e.stop(Duration::ZERO).await;

    // The spare channel has them too.
    a.e.set_spare(Some((2, "Spare".into())));
    until("the copies", || a.e.spare_state().is_some_and(|s| s.whole > 0 && s.there == s.of)).await;
    let c = pc(&w.fake.spare(), &w.key);
    until("the spare", || c.e.is_ready()).await;
    assert!(c.text(&format!("From Telegram/{name}")).await == *bytes && c.text("mine.bin").await == own);

    // Moved to the spare, one that wasn't copied goes up sealed.
    let id = a.e.look(|ix| ix.find("From Telegram/x")).unwrap();
    let x = a.text("From Telegram/x").await;
    let mut m = a.e.copies();
    m.remove(&more[0]);
    a.e.keep_copies(&m);
    assert_eq!(a.e.move_to_spare().await.unwrap().2, 0);
    let a = a.restart(&w.fake.spare(), &w.key).await;
    until("ready there", || a.e.is_ready()).await;
    a.all_up().await;
    assert!(!a.e.is_open(id) && a.text("From Telegram/x").await == x);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn files_from_other_chats_can_be_sealed() {
    let w = world();
    let a = pc(&w.fake, &w.key);
    until("ready", || a.e.is_ready()).await;
    let to = a.e.new_folder(Id::ROOT, "In").unwrap();
    let sent: Vec<(String, Vec<u8>, i32)> = [10, 777_777, 5 * BLOCK_PLAIN + 1]
        .iter()
        .map(|n| {
            let (name, b) = (format!("f{n}"), noise(*n));
            let m = w.fake.forward(&name, &b);
            (name, b, m)
        })
        .collect();
    a.e.look_for_strays();
    until("finding them", || a.e.stray_count() == 3).await;
    let msgs: Vec<i32> = sent.iter().map(|s| s.2).collect();
    assert_eq!(a.e.take_strays(&msgs, to).await.unwrap(), 3);
    a.e.publish().await.unwrap();

    // Cut off in the middle, it goes on. What's there stays there till then.
    w.fake.slow.store(150, Relaxed);
    a.e.seal(&[to]);
    until("the first", || !a.e.is_open(a.e.look(|ix| ix.find("In/f10")).unwrap())).await;
    let a = a.restart(&w.fake, &w.key).await;
    assert!(w.fake.ids().contains(&msgs[2]));
    w.fake.slow.store(0, Relaxed);
    let ids: Vec<Id> = sent.iter().map(|s| a.e.look(|ix| ix.find(&format!("In/{}", s.0))).unwrap()).collect();
    until("all of them", || ids.iter().all(|i| !a.e.is_open(*i))).await;
    a.all_up().await;
    a.e.publish().await.unwrap();
    until("the open ones to go", || msgs.iter().all(|m| !w.fake.ids().contains(m))).await;
    for m in w.fake.ids() {
        let b = std::fs::read(w.fake.doc_path(m)).unwrap();
        assert!(!b.windows(10).any(|x| x == sent[0].1.as_slice()));
    }
    // Even without the list they come back now.
    w.fake.delete(&a.e.list_messages()).await.unwrap();
    a.e.stop(Duration::ZERO).await;
    let b = pc(&w.fake, &w.key);
    until("restoring", || b.e.is_ready()).await;
    for (name, bytes, _) in &sent {
        assert!(b.text(&format!("In/{name}")).await == *bytes, "{name}");
    }

    // Changing one's mind.
    let m = w.fake.forward("big", &noise(20 * BLOCK_PLAIN));
    b.e.look_for_strays();
    until("one more", || b.e.stray_count() == 1).await;
    b.e.take_strays(&[m], Id::ROOT).await.unwrap();
    let id = b.e.look(|ix| ix.find("big")).unwrap();
    w.fake.slow.store(100, Relaxed);
    b.e.seal(&[id]);
    until("beginning", || b.e.transfers().iter().any(|t| t.kind == Way::Seal && t.done > 0)).await;
    b.e.dont_seal(id);
    until("stopping", || b.e.transfers().is_empty()).await;
    w.fake.slow.store(0, Relaxed);
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(b.e.is_open(id) && w.fake.ids().contains(&m));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn other_programs_get_a_copy_where_theres_no_folder() {
    let w = world();
    let a = pc(&w.fake, &w.key);
    let (p, bytes) = w.file("Report.pdf", 2 * BLOCK_PLAIN + 5);
    a.e.add_path(Id::ROOT, &p);
    a.e.go_up.notify_waiters();
    a.all_up().await;
    let odd = a.e.add_bytes(Id::ROOT, "..\\..\\a:b?.txt", b"odd").unwrap();
    until("closing", || a.e.work(odd).is_none()).await;
    a.all_up().await;
    without(&[&p]);
    let ids = [a.e.look(|ix| ix.find("Report.pdf")).unwrap(), odd];
    a.e.free_space(&ids);
    let dir = a.dir.path().join("open");
    let one = a.e.hand_out(ids[0], dir.clone()).await.unwrap();
    assert_eq!((one.file_name().unwrap().to_str().unwrap(), std::fs::read(&one).unwrap()), ("Report.pdf", bytes));
    // Nobody should work on it in vain.
    assert!(std::fs::metadata(&one).unwrap().permissions().readonly());
    let two = a.e.hand_out(ids[1], dir.clone()).await.unwrap();
    assert_eq!(std::fs::read(&two).unwrap(), b"odd");
    assert_eq!(two.parent().unwrap().parent().unwrap(), dir, "whatever it's called, it stays in there");
    assert!(!one.exists(), "the one before is gone");
}

/// Names come from other people, too. None may lead out of the folder that was
/// chosen, on any system.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn saved_copies_stay_in_their_folder() {
    let w = world();
    let a = pc(&w.fake, &w.key);
    let names = ["..\\..\\up.bat", "C:\\Windows\\x", "a:hidden", "nul", "CON.txt", "end.", "same.txt", "SAME.txt"];
    let dir = a.e.new_folder(Id::ROOT, "..\\out").unwrap();
    let ids: Vec<Id> = names.iter().map(|n| a.e.add_bytes(dir, n, n.as_bytes()).unwrap()).collect();
    until("closing", || ids.iter().all(|id| a.e.work(*id).is_none())).await;
    a.all_up().await;
    let to = w.files.path().join("deep/er/chosen");
    std::fs::create_dir_all(&to).unwrap();
    a.e.save_copies(&[dir], &to);
    let began = Instant::now();
    while !a.e.transfers().is_empty() {
        assert!(began.elapsed() < Duration::from_secs(20), "{:?}", a.e.transfers().iter().map(|t| format!("{:?}", t.state)).collect::<Vec<_>>());
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let mut got = vec![];
    let mut left = vec![w.files.path().to_path_buf()];
    while let Some(d) = left.pop() {
        for f in std::fs::read_dir(d).unwrap() {
            let f = f.unwrap();
            if f.file_type().unwrap().is_dir() { left.push(f.path()) } else { got.push((f.path(), std::fs::read_to_string(f.path()).unwrap())) }
        }
    }
    assert!(got.iter().all(|(p, _)| p.starts_with(&to)), "{got:?}");
    let mut words: Vec<&str> = got.iter().map(|g| g.1.as_str()).collect();
    let mut want = names.to_vec();
    words.sort();
    want.sort();
    assert_eq!(words, want, "all of them, and none over another");
}

/// Right after the start, originals are looked for, and a folder may be added
/// at the same moment. Each needs what the other holds, so neither may wait
/// for the other.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_folder_can_be_added_right_after_the_start() {
    let w = world();
    let a = pc(&w.fake, &w.key);
    until("ready", || a.e.is_ready()).await;
    let root = w.files.path().join("Folder");
    std::fs::create_dir_all(&root).unwrap();
    let path = crate::os::real(&root).unwrap();
    let (tx, done) = std::sync::mpsc::channel();
    let (one, two) = (a.e.clone(), a.e.clone());
    let other = tx.clone();
    // Not waited for if it hangs, or the test would hang as well.
    std::thread::spawn(move || {
        (0..3000).for_each(|_| one.find_origins());
        let _ = tx.send(());
    });
    std::thread::spawn(move || {
        for _ in 0..300 {
            two.add_backup(&root, None).unwrap();
            two.stop_backup(&path);
        }
        let _ = other.send(());
    });
    for _ in 0..2 {
        let done = tokio::task::block_in_place(|| done.recv_timeout(Duration::from_secs(25)));
        if done.is_err() {
            // Nothing would ever end here, not even this test.
            eprintln!("they wait for each other");
            std::process::exit(101);
        }
    }
}

/// Changed, and deleted before the change was up.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn whats_in_the_trash_isnt_waited_for_and_comes_back_whole() {
    let w = world();
    let a = pc(&w.fake, &w.key);
    let id = a.e.add_bytes(Id::ROOT, "doc.txt", b"one").unwrap();
    until("the first", || a.e.look(|ix| ix.get(id).is_some_and(|i| i.is_up()))).await;
    a.all_up().await;
    a.e.pause(true);
    let f = a.e.open_work(id, true, Duration::from_secs(5)).await.unwrap();
    f.write(0, b"two").unwrap();
    a.e.close_work(id);
    until("closing", || a.e.work(id).is_none()).await;
    assert_eq!(a.e.transfers().len(), 1);
    a.e.trash(&[id]);
    a.e.pause(false);
    assert!(a.e.transfers().is_empty());
    a.e.restore_items(&[id]);
    a.all_up().await;
    a.e.free_space(&[id]);
    assert_eq!(a.text("doc.txt").await, b"two");
}
