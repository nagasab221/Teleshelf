//! How far an upload is, from outside: `progress <shelf.db>`. Reads only.
use teleshelf::engine::{Source, peek};
fn main() -> anyhow::Result<()> {
    let (waiting, items) = peek(std::env::args().nth(1).expect("a database").as_ref())?;
    let files: Vec<_> = items.iter().filter(|i| !i.is_dir() && !i.dead).collect();
    let up: Vec<_> = files.iter().filter(|i| i.is_up()).collect();
    let sum = |it: &mut dyn Iterator<Item = u64>| it.sum::<u64>() as f64 / 1e6;
    println!("files {}, up {} ({:.0} MB), waiting {} ({:.0} MB)", files.len(), up.len(), sum(&mut up.iter().map(|i| i.size())), waiting.len(), sum(&mut waiting.iter().map(|w| w.1)));
    // Neither up nor waiting would be a file we lost sight of.
    for i in files.iter().filter(|i| !i.is_up() && !waiting.iter().any(|w| w.0 == i.id)) {
        println!("LOST {}", i.name);
    }
    for (id, size, why, _) in waiting.iter().filter(|w| w.2.is_some()) {
        println!("FAILED {} {size}: {}", files.iter().find(|i| i.id == *id).map_or("?", |i| &i.name), why.as_deref().unwrap_or(""));
    }
    for (_, size, _, s) in &waiting {
        if let Source::File { path, stamp } = s {
            match std::fs::metadata(path) {
                Ok(m) if m.len() == *size && teleshelf::engine::Stamp::of(&m) == *stamp => {}
                Ok(_) => println!("CHANGED {}", path.display()),
                Err(e) => println!("MISSING {}: {e}", path.display()),
            }
        }
    }
    let mut dirs = std::collections::BTreeMap::<_, u32>::new();
    waiting.iter().for_each(|w| if let Source::File { path, .. } = &w.3 { *dirs.entry(path.parent().map(|p| p.display().to_string())).or_default() += 1 });
    println!("from {dirs:?}, largest left {:.0} MB", waiting.iter().map(|w| w.1).max().unwrap_or(0) as f64 / 1e6);
    Ok(())
}
