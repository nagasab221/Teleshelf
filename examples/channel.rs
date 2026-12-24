//! What's in the test channel. `channel <login folder> <bot variable> [post]`
use std::path::Path;
use std::time::Duration;
use teleshelf::tg::{Creds, Patience, Tg, Upload};
#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let v = |n: &str| std::env::var(n).unwrap();
    let login = serde_json::from_slice(&std::fs::read(Path::new(&a[0]).join("login"))?)?;
    let tg = Tg::new(Creds { api_id: v("TS_API_ID").parse()?, api_hash: v("TS_API_HASH"), bot_token: v(&a[1]) }, Some(login));
    let p = Patience::For(Duration::from_secs(30));
    tg.connect(p).await?;
    tg.use_channel(v("TS_CHANNEL").parse()?, p).await?;
    if a.get(2).is_some_and(|c| c == "post") {
        let up = Upload { file: i64::from_le_bytes(teleshelf::crypto::random()), bytes: 5 };
        tg.upload_block(&up, 0, b"hello".to_vec()).await?;
        println!("posted {}", tg.send(&up, "hello-test.txt", "", i64::from_le_bytes(teleshelf::crypto::random())).await?.id);
        return Ok(());
    }
    if a.get(2).is_some_and(|c| c == "unpost") {
        tg.delete(&[a[3].parse()?]).await?;
    }
    let top = tg.newest().await?;
    println!("newest {top}, pinned {:?}", tg.pinned(p).await?.map(|m| m.id));
    for from in (1..=top).step_by(100) {
        let ids: Vec<i32> = (from..(from + 100).min(top + 1)).collect();
        for m in tg.messages(&ids, p).await? {
            println!("{:>5} {}", m.id, m.doc.as_ref().map_or("no file".into(), |d| format!("{} {}", d.size, d.name)));
        }
    }
    Ok(())
}
