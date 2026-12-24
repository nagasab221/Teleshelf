//! Tries the system's password store with made-up codes. Set TELESHELF_HOME.
use teleshelf::home::{Home, Secrets};
#[tokio::main]
async fn main() -> anyhow::Result<()> {
    anyhow::ensure!(std::env::var_os("TELESHELF_HOME").is_some(), "not with the real shelf");
    let h = Home::find();
    println!("nothing yet: {}", h.secrets().await?.is_none());
    let s = |n: i32| Secrets { api_id: n, api_hash: "made up".into(), bot_token: "1:made-up".into(), key: [n as u8; 16] };
    println!("in the store: {}", h.keep_secrets(&s(1)).await?);
    println!("read back: {}", h.secrets().await?.is_some_and(|x| x.api_id == 1 && x.key == [1; 16]));
    h.keep_secrets(&s(2)).await?;
    println!("changed: {}", h.secrets().await?.is_some_and(|x| x.api_id == 2));
    h.forget_secrets().await;
    println!("gone again: {}", h.secrets().await?.is_none());
    Ok(())
}
