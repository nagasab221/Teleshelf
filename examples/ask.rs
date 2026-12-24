//! Tries the checks of the setup against the real Telegram.
use teleshelf::tg::{Creds, Tg};
use std::time::Duration;
#[tokio::main]
async fn main() {
    let v = |n: &str| std::env::var(n).unwrap();
    let (id, hash) = (v("TS_API_ID").parse::<i32>().unwrap(), v("TS_API_HASH"));
    let mut wrong = hash.clone().into_bytes();
    wrong[3] = if wrong[3] == b'a' { b'b' } else { b'a' };
    for (what, id, hash) in [("good", id, hash.clone()), ("wrong hash", id, String::from_utf8(wrong).unwrap()), ("wrong id", id + 1, hash.clone())] {
        let tg = Tg::new(Creds { api_id: id, api_hash: hash, bot_token: String::new() }, None);
        println!("{what}: {:?}", tg.check_api().await);
        tg.close();
    }
    let me = Tg::new(Creds { api_id: id, api_hash: hash.clone(), bot_token: v("TS_BOT_B") }, None);
    println!("bot: {:?}", me.connect(teleshelf::tg::Patience::For(Duration::from_secs(30))).await);
    println!("hearing (30 s)…");
    println!("{:?}", tokio::time::timeout(Duration::from_secs(30), me.hear_channel()).await.map(|r| r.map(|c| c.id != 0)));
}
