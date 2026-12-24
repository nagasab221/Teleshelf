//! A shelf without a window, for trying things against the real Telegram.
//! `shelf <data folder> <bot token variable> <recovery key> <command> …`

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use teleshelf::crypto::RecoveryKey;
use teleshelf::engine::{Engine, Going2, Limits};
use teleshelf::model::{Id, PART_BLOCKS};
use teleshelf::remote::Remote;
use teleshelf::tg::{Creds, Login, Tg};

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let a: Vec<String> = std::env::args().skip(1).collect();
    if a.first().is_some_and(|a| a == "newkey") {
        println!("{}", RecoveryKey::new_random().text());
        return Ok(());
    }
    let var = |n: &str| std::env::var(n).unwrap_or_else(|_| panic!("{n} isn't set"));
    let (dir, bot, key) = (Path::new(&a[0]), &a[1], RecoveryKey::parse(&a[2]).expect("a recovery key"));
    std::fs::create_dir_all(dir)?;
    let creds = Creds { api_id: var("TS_API_ID").parse()?, api_hash: var("TS_API_HASH"), bot_token: var(bot) };
    let login: Option<Login> = std::fs::read(dir.join("login")).ok().and_then(|b| serde_json::from_slice(&b).ok());
    let tg = Tg::new(creds, login);
    let parts = std::env::var("PART").ok().map_or(PART_BLOCKS, |p| p.parse().unwrap());
    let e = Engine::open(dir, &key, Remote::Tg(tg.clone()), var("TS_CHANNEL").parse()?, Limits::default(), parts)?;
    e.start();
    let began = Instant::now();
    while !e.is_ready() {
        tokio::time::sleep(Duration::from_millis(50)).await;
        if let Some(p) = e.restore_state().and_then(|r| r.problem) {
            anyhow::bail!("{p}");
        }
        anyhow::ensure!(began.elapsed() < Duration::from_secs(60), "not ready after a minute: {:?}", e.restore_state());
    }
    std::fs::write(dir.join("login"), serde_json::to_vec(&tg.login())?)?;
    println!("ready after {:.1} s, {:?}", began.elapsed().as_secs_f32(), e.restore_state());
    let find = |p: &str| e.look(|ix| ix.find(p)).unwrap_or_else(|| panic!("{p} isn't there"));
    let began = Instant::now();
    match a[3].as_str() {
        "ls" => e.look(|ix| {
            for id in ix.below(Id::ROOT).into_iter().skip(1) {
                let i = ix.get(id).unwrap();
                println!("{:>12} {} {}", i.size(), if i.is_dir() || i.is_up() { ' ' } else { '…' }, ix.path(id));
            }
        }),
        "put" => {
            for p in &a[4..] {
                e.add_path(Id::ROOT, Path::new(p));
            }
            wait(&e).await;
        }
        "get" => {
            e.save_copies(&a[5..].iter().map(|p| find(p)).collect::<Vec<_>>(), &PathBuf::from(&a[4]));
            wait(&e).await;
        }
        "read" => {
            // at, length, path
            let (at, len): (u64, usize) = (a[4].parse()?, a[5].parse()?);
            let b = e.read(find(&a[6]), at, len, Duration::from_secs(60)).await.map_err(|e| anyhow::anyhow!("{e}"))?;
            println!("{} bytes in {:.2} s, {}", b.len(), began.elapsed().as_secs_f32(), blake3::hash(&b).to_hex());
        }
        "rm" => {
            e.purge(&a[4..].iter().map(|p| find(p)).collect::<Vec<_>>());
        }
        "check" => println!("missing: {:?}", e.verify(|n, of| println!("{n}/{of}")).await?),
        "lose-list" => {
            // As if someone deleted it.
            e.remote.delete(&e.list_messages()).await?;
            e.remote.close();
            return Ok(());
        }
        "wipe" => {
            // Everything this shelf ever sent, and nothing else.
            e.purge(&e.look(|ix| ix.children(Id::ROOT).map(|i| i.id).collect::<Vec<_>>()));
            e.publish_now().await?;
            let lists = e.list_messages();
            e.remote.delete(&lists).await?;
            println!("deleted the lists {lists:?}");
            e.remote.close();
            return Ok(());
        }
        c => panic!("{c}?"),
    }
    println!("done after {:.1} s", began.elapsed().as_secs_f32());
    e.stop(Duration::from_secs(60)).await;
    if e.unpublished() {
        println!("the list isn't up to date");
    }
    Ok(())
}

async fn wait(e: &Engine) {
    let mut last = Instant::now();
    loop {
        let t = e.transfers();
        if t.is_empty() {
            return;
        }
        if last.elapsed() > Duration::from_secs(10) {
            last = Instant::now();
            let s = e.remote.status().borrow().clone();
            println!("{} left, {}: {}/{} up {} KB/s down {} KB/s {:?} pause {}", t.len(), t[0].name, t[0].done, t[0].size, e.up.speed() / 1000, e.down.speed() / 1000, t[0].state, (s.paused_until - teleshelf::model::now()).max(0) / 1000);
        }
        if t.iter().all(|t| matches!(t.state, Going2::Failed(_))) {
            println!("failed: {t:?}");
            return;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}
