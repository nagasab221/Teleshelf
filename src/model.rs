//! Files and folders, and the labels their parts carry.

use crate::crypto::{self, BLOCK_PLAIN, Key};
use serde::{Deserialize, Serialize};

pub fn now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64)
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize, Default)]
pub struct Id(pub [u8; 16]);

impl Id {
    /// The folder everything is in.
    pub const ROOT: Id = Id([0; 16]);
    /// Places outside of all folders, see `engine::own`: things of
    /// Teleshelf's own, albums, and which file is in which album.
    pub const OWN: Id = Id([0xFE; 16]);
    pub const ALBUMS: Id = Id([0xFD; 16]);
    pub const MEMBERS: Id = Id([0xFC; 16]);
    pub fn is_hidden_place(&self) -> bool {
        matches!(*self, Id::OWN | Id::ALBUMS | Id::MEMBERS)
    }
    pub fn new() -> Id {
        Id(crypto::random())
    }
    pub fn hex(&self) -> String {
        self.0.iter().map(|b| format!("{b:02x}")).collect()
    }
    pub fn from_hex(s: &str) -> Option<Id> {
        if s.len() != 32 || !s.is_ascii() {
            return None;
        }
        let mut b = [0; 16];
        for (i, x) in b.iter_mut().enumerate() {
            *x = u8::from_str_radix(&s[2 * i..2 * i + 2], 16).ok()?;
        }
        Some(Id(b))
    }
}
impl std::fmt::Debug for Id {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", &self.hex()[..8])
    }
}

/// One message in the channel, holding up to [`PART_BLOCKS`] blocks of a file.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Part {
    pub msg: i32,
    /// The whole document, with the preview and the trailer.
    pub bytes: u64,
    /// BLAKE3 of what this part holds of the file.
    pub hash: [u8; 32],
}

/// Where the preview picture is within the first part.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Preview {
    pub at: u64,
    pub len: u32,
}

/// What's known about a picture, video or sound.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Facts {
    pub width: u32,
    pub height: u32,
    /// Milliseconds.
    pub length: u32,
}

/// 1.89 GB: below Telegram's 2000 MiB (4000 blocks), with room to spare.
pub const PART_BLOCKS: u32 = 3600;

/// What a file holds. Replaced as a whole when the file changes.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Content {
    /// New with every change; part of what the chunks are sealed with.
    pub sid: Id,
    /// Milliseconds since 1970: the newer of two is the one that counts.
    pub made: i64,
    pub size: u64,
    #[serde(with = "key_bytes")]
    pub key: Key,
    pub part_blocks: u32,
    /// Those that are in the channel. All of them once `parts.len()` is
    /// [`Content::part_count`].
    pub parts: Vec<Part>,
    pub preview: Option<Preview>,
    pub facts: Facts,
}

mod key_bytes {
    use super::Key;
    use serde::{Deserialize, Deserializer, Serialize, Serializer};
    pub fn serialize<S: Serializer>(k: &Key, s: S) -> Result<S::Ok, S::Error> {
        k.0.serialize(s)
    }
    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Key, D::Error> {
        Ok(Key(<[u8; 32]>::deserialize(d)?))
    }
}

impl Content {
    pub fn new(size: u64, part_blocks: u32) -> Content {
        Content { sid: Id::new(), made: now(), size, key: Key::new_random(), part_blocks, parts: vec![], preview: None, facts: Facts::default() }
    }
    /// A file as somebody else sent it to the channel: one message, and not
    /// sealed. There's no field for that, as older versions read these too;
    /// its key is all zeros. Its checksum isn't known.
    pub fn plain(msg: i32, size: u64, facts: Facts) -> Content {
        let parts = vec![Part { msg, bytes: size, hash: [0; 32] }];
        Content { key: Key([0; 32]), parts, facts, ..Content::new(size, 1 << 20) }
    }
    pub fn is_sealed(&self) -> bool {
        self.key.0 != [0; 32]
    }
    pub fn part_plain(&self) -> u64 {
        self.part_blocks as u64 * BLOCK_PLAIN as u64
    }
    pub fn part_count(&self) -> u32 {
        self.size.div_ceil(self.part_plain()).max(1) as u32
    }
    /// Safe in the channel: the second tick.
    pub fn is_up(&self) -> bool {
        self.parts.len() as u32 == self.part_count()
    }
    pub fn block_count(&self) -> u64 {
        self.size.div_ceil(BLOCK_PLAIN as u64).max(1)
    }
    /// How much of the file block `n` holds.
    pub fn block_len(&self, n: u64) -> usize {
        self.size.saturating_sub(n * BLOCK_PLAIN as u64).min(BLOCK_PLAIN as u64) as usize
    }
    /// How much of the file part `n` holds.
    pub fn part_len(&self, n: u32) -> u64 {
        self.size.saturating_sub(n as u64 * self.part_plain()).min(self.part_plain())
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Item {
    pub id: Id,
    pub parent: Id,
    pub name: String,
    /// `None` for a folder.
    pub content: Option<Content>,
    /// Milliseconds since 1970, all of these.
    pub modified: i64,
    pub added: i64,
    /// When this entry last changed: the newer one wins between two computers.
    pub rev: i64,
    /// When it was put in the trash; 0 if it's not there.
    pub trashed: i64,
    /// Gone for good. Kept for a while so that other computers hear of it.
    pub dead: bool,
    pub pinned: bool,
    /// A folder's colour and picture, if chosen by hand.
    pub look: Option<(u8, u8)>,
}

impl Item {
    pub fn is_dir(&self) -> bool {
        self.content.is_none()
    }
    pub fn size(&self) -> u64 {
        self.content.as_ref().map_or(0, |c| c.size)
    }
    pub fn is_up(&self) -> bool {
        self.content.as_ref().is_none_or(Content::is_up)
    }
    /// In the channel as somebody else sent it, not sealed.
    pub fn is_open(&self) -> bool {
        self.content.as_ref().is_some_and(|c| !c.is_sealed())
    }
}

/// What each part says about itself, sealed: enough to put the file back
/// without the file list.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Label {
    pub id: Id,
    pub sid: Id,
    pub made: i64,
    pub part: u32,
    pub size: u64,
    pub part_blocks: u32,
    pub key: [u8; 32],
    pub hash: [u8; 32],
    pub modified: i64,
    pub added: i64,
    pub preview: Option<Preview>,
    pub facts: Facts,
    /// With `/` between. Cut short in the caption if it's too long there.
    pub path: String,
    pub cut: bool,
}

/// The caption of a copy of the file list.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ListLabel {
    pub sid: Id,
    pub made: i64,
    pub device: [u8; 8],
    /// Everything in the channel up to this message is accounted for.
    pub upto: i32,
    pub items: u32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Caption {
    File(Label),
    List(ListLabel),
}

/// The most Telegram allows in a caption is 1024 characters.
const CAPTION_MAX: usize = 1024;
/// At the end of each part, so that parts downloaded by hand can be told apart.
pub const TRAILER: usize = 4096;

fn b64() -> base64::engine::GeneralPurpose {
    base64::engine::general_purpose::STANDARD_NO_PAD
}

impl Caption {
    fn pack(&self) -> Vec<u8> {
        let mut v = vec![1];
        v.extend(postcard::to_stdvec(self).expect("labels can be written"));
        v
    }
    fn unpack(b: &[u8]) -> Option<Caption> {
        (b.first() == Some(&1)).then(|| postcard::from_bytes(&b[1..]).ok()).flatten()
    }

    pub fn text(&self, key: &Key) -> String {
        use base64::Engine;
        let mut c = self.clone();
        loop {
            let t = b64().encode(crypto::seal(key, b"caption", &c.pack()));
            if t.len() <= CAPTION_MAX {
                return t;
            }
            let Caption::File(l) = &mut c else { unreachable!("list labels are short") };
            // The end of the path matters most: it's the name.
            let over = (t.len() - CAPTION_MAX) * 3 / 4 + 8;
            let mut from = over.min(l.path.len());
            while !l.path.is_char_boundary(from) {
                from += 1;
            }
            l.path = l.path[from..].into();
            l.cut = true;
        }
    }

    pub fn read(key: &Key, text: &str) -> Option<Caption> {
        use base64::Engine;
        let sealed = b64().decode(text.trim()).ok()?;
        Caption::unpack(&crypto::open(key, b"caption", &sealed).ok()?)
    }
}

impl Label {
    /// Always [`TRAILER`] bytes.
    pub fn trailer(&self, key: &Key) -> Vec<u8> {
        let room = TRAILER - crypto::OVERHEAD;
        let mut l = self.clone();
        let mut b = loop {
            let b = Caption::File(l.clone()).pack();
            if b.len() <= room {
                break b;
            }
            let mut from = (b.len() - room + 4).min(l.path.len());
            while !l.path.is_char_boundary(from) {
                from += 1;
            }
            l.path = l.path[from..].into();
            l.cut = true;
        };
        b.resize(room, 0);
        crypto::seal(key, b"trailer", &b)
    }

    pub fn from_trailer(key: &Key, sealed: &[u8]) -> Option<Label> {
        let b = crypto::open(key, b"trailer", sealed).ok()?;
        if b.first() != Some(&1) {
            return None;
        }
        match postcard::take_from_bytes(&b[1..]).ok()?.0 {
            Caption::File(l) => Some(l),
            Caption::List(_) => None,
        }
    }
}

/// Rounds up to what Telegram lets one start reading from.
pub fn aligned(n: u64) -> u64 {
    n.div_ceil(4096) * 4096
}

/// Names no file system or person should have to deal with are put right.
pub fn clean_name(name: &str) -> Option<String> {
    let mut n: String = name.chars().map(|c| if c == '/' || c == '\0' { '_' } else { c }).collect();
    while n.len() > 255 {
        n.pop();
    }
    (!n.is_empty() && n != "." && n != "..").then_some(n)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn label(path: String) -> Label {
        Label { id: Id::new(), sid: Id::new(), made: now(), part: 3, size: 1 << 41, part_blocks: PART_BLOCKS, key: crypto::random(), hash: crypto::random(), modified: now(), added: now(), preview: Some(Preview { at: 1 << 30, len: 20000 }), facts: Facts { width: 3840, height: 2160, length: 7_200_000 }, path, cut: false }
    }

    #[test]
    fn captions_fit_and_come_back() {
        let k = Key::new_random();
        let l = Caption::File(label("Films/Sintel 4K.mkv".into()));
        let t = l.text(&k);
        assert!(t.len() < 400, "{}", t.len());
        assert_eq!(Caption::read(&k, &t), Some(l));
        assert_eq!(Caption::read(&Key::new_random(), &t), None);
        assert_eq!(Caption::read(&k, "hello there"), None);

        let deep = format!("{}/نهاية الملف.mkv", vec!["مجلد طويل"; 200].join("/"));
        let t = Caption::File(label(deep.clone())).text(&k);
        assert!(t.len() <= CAPTION_MAX);
        let Some(Caption::File(l)) = Caption::read(&k, &t) else { panic!() };
        assert!(l.cut && deep.ends_with(&l.path) && l.path.ends_with("/نهاية الملف.mkv"));
    }

    #[test]
    fn trailers_keep_long_paths() {
        let k = Key::new_random();
        let long = vec!["a folder with a long name"; 100].join("/");
        for p in ["x", long.as_str()] {
            let l = label(p.into());
            let t = l.trailer(&k);
            assert_eq!(t.len(), TRAILER);
            assert_eq!(Label::from_trailer(&k, &t), Some(l));
        }
        let t = label("é".repeat(9000)).trailer(&k);
        assert!(Label::from_trailer(&k, &t).unwrap().cut);
    }

    #[test]
    fn parts_add_up() {
        let plain = PART_BLOCKS as u64 * BLOCK_PLAIN as u64;
        for (size, parts) in [(0, 1), (1, 1), (plain, 1), (plain + 1, 2), (10 * plain, 10)] {
            let c = Content::new(size, PART_BLOCKS);
            assert_eq!(c.part_count(), parts);
            assert_eq!((0..parts).map(|p| c.part_len(p)).sum::<u64>(), size);
        }
        // With the preview and the trailer, a full part stays below the limit.
        assert!(PART_BLOCKS as u64 * crypto::BLOCK as u64 + (1 << 20) < 2000 << 20);
    }
}
