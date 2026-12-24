//! A mounted shelf on a pretend channel: `fakemount <data folder> <mount at>`.
//! Runs until its input ends.

fn main() -> anyhow::Result<()> {
    use std::path::Path;
    use teleshelf::{crypto::RecoveryKey, engine::*, fake::Fake, mount::Mount, remote::Remote};
    let a: Vec<String> = std::env::args().collect();
    let rt = tokio::runtime::Runtime::new()?;
    let _in = rt.enter();
    let fake = Fake::new(Path::new(&a[1]).join("tg"));
    if let Ok(s) = std::env::var("SLOW") {
        fake.slow.store(s.parse()?, std::sync::atomic::Ordering::Relaxed);
    }
    let e = Engine::open(&Path::new(&a[1]).join("shelf"), &RecoveryKey::from_bytes([7; 16]), Remote::Fake(fake), 1, Limits::default(), 8)?;
    e.start();
    let (m, aside) = Mount::new(e.clone(), Path::new(&a[2]))?;
    println!("mounted {} aside {aside:?}", m.is_alive());
    for l in std::io::stdin().lines() {
        match l?.as_str() {
            "free" => {
                let all = e.look(|ix| ix.below(teleshelf::model::Id::ROOT));
                e.free_space(&all);
                println!("cache {}", e.cache_size());
            }
            "wait" => {
                while !e.transfers().is_empty() {
                    std::thread::sleep(std::time::Duration::from_millis(50));
                }
                println!("all up");
            }
            "trash" => println!("trash {:?}", e.look(|ix| ix.trash().map(|i| i.name.clone()).collect::<Vec<_>>())),
            _ => {}
        }
    }
    drop(m);
    rt.block_on(e.stop(std::time::Duration::from_secs(5)));
    Ok(())
}
