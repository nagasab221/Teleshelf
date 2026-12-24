//! Fills a shelf's list with made-up files, to see how it copes with many.
use teleshelf::crypto::BLOCK_PLAIN;
use teleshelf::index::Index;
use teleshelf::model::{Content, Id, Part};
fn main() {
    let a: Vec<String> = std::env::args().collect();
    let mut ix = Index::open(a[1].as_ref()).unwrap();
    let n: usize = a[2].parse().unwrap();
    let t = std::time::Instant::now();
    let kinds = ["jpg", "mp4", "pdf", "txt", "zip", "png", "mp3", "bin"];
    ix.together(|ix| {
        for k in 0..n {
            // A fifth of all in one folder, the rest over three hundred.
            let f = if k % 5 == 0 { "Camera".to_string() } else { format!("Archive {}/Part {}", k % 60, k % 300) };
            let f = ix.folders(Id::ROOT, &f);
            let size = 1000 + (k as u64 * 7919) % 90_000_000;
            let mut c = Content::new(size, 3600);
            c.parts = vec![Part { msg: k as i32 + 1, bytes: size + BLOCK_PLAIN as u64, hash: [k as u8; 32] }];
            if k % 8 < 2 {
                (c.facts.width, c.facts.height) = ([1600, 900, 1200][k % 3], 1100);
            }
            let mut i = ix.new_item(f, &format!("File {k:06}.{}", kinds[k % 8]), Some(c));
            i.added -= (n - k) as i64 * 60_000;
            i.modified = i.added;
            ix.put(i, true);
        }
    });
    println!("{n} files in {:.1} s", t.elapsed().as_secs_f32());
}
