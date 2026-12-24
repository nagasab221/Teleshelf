//! Everything that is locked before it leaves this computer.
//!
//! A shelf has one 128-bit recovery key. The keys for the file list and the
//! labels are derived from it; every version of every file has a random key of
//! its own, so that one file can be handed on without the rest.

use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};
use zeroize::{Zeroize, ZeroizeOnDrop};

/// A nonce in front and a tag behind.
pub const OVERHEAD: usize = 24 + 16;
/// What's sealed in one go, sealed. Four of them fill one of Telegram's blocks,
/// so any place in a file can be read without what's before it.
pub const CHUNK: usize = 128 * 1024;
pub const CHUNK_PLAIN: usize = CHUNK - OVERHEAD;
/// The most Telegram takes or gives at once.
pub const BLOCK: usize = 512 * 1024;
pub const CHUNKS_PER_BLOCK: usize = BLOCK / CHUNK;
/// What a block holds of the file itself.
pub const BLOCK_PLAIN: usize = CHUNK_PLAIN * CHUNKS_PER_BLOCK;

#[derive(Clone, Zeroize, ZeroizeOnDrop, PartialEq, Eq)]
pub struct Key(pub [u8; 32]);

impl std::fmt::Debug for Key {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Key(..)")
    }
}

pub fn random<const N: usize>() -> [u8; N] {
    let mut b = [0; N];
    getrandom::fill(&mut b).expect("the system has random numbers");
    b
}

impl Key {
    pub fn new_random() -> Key {
        Key(random())
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct Broken;
impl std::fmt::Display for Broken {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("the data is damaged or the key is wrong")
    }
}
impl std::error::Error for Broken {}

/// A key from something a person remembers. Slow on purpose, so that trying
/// many takes long.
pub fn slow_key(words: &str, salt: &[u8; 16]) -> [u8; 32] {
    let p = argon2::Params::new(64 << 10, 3, 1, Some(32)).expect("good numbers");
    let mut k = [0u8; 32];
    argon2::Argon2::new(argon2::Algorithm::Argon2id, argon2::Version::V0x13, p).hash_password_into(words.as_bytes(), salt, &mut k).expect("there's memory for it");
    k
}

/// Nonce, then what's sealed. `about` isn't stored but has to be the same when
/// opening.
pub fn seal(key: &Key, about: &[u8], plain: &[u8]) -> Vec<u8> {
    let nonce: [u8; 24] = random();
    let c = XChaCha20Poly1305::new((&key.0).into());
    let sealed = c.encrypt(&XNonce::from(nonce), Payload { msg: plain, aad: about }).expect("sealing doesn't fail in memory");
    let mut out = Vec::with_capacity(24 + sealed.len());
    out.extend_from_slice(&nonce);
    out.extend_from_slice(&sealed);
    out
}

pub fn open(key: &Key, about: &[u8], sealed: &[u8]) -> Result<Vec<u8>, Broken> {
    if sealed.len() < OVERHEAD {
        return Err(Broken);
    }
    let nonce: [u8; 24] = sealed[..24].try_into().expect("24 bytes");
    XChaCha20Poly1305::new((&key.0).into()).decrypt(&XNonce::from(nonce), Payload { msg: &sealed[24..], aad: about }).map_err(|_| Broken)
}

/// Ties a chunk to what it's part of and its place there, so that none can be
/// swapped.
fn place(id: &[u8; 16], chunk: u64) -> [u8; 24] {
    let mut a = [0; 24];
    a[..16].copy_from_slice(id);
    a[16..].copy_from_slice(&chunk.to_le_bytes());
    a
}

/// Seals one block's worth of a file (or less, at its end).
pub fn seal_block(key: &Key, id: &[u8; 16], block: u64, plain: &[u8]) -> Vec<u8> {
    debug_assert!(plain.len() <= BLOCK_PLAIN);
    let first = block * CHUNKS_PER_BLOCK as u64;
    let mut out = Vec::with_capacity(plain.len() + CHUNKS_PER_BLOCK * OVERHEAD);
    if plain.is_empty() {
        return seal(key, &place(id, first), plain);
    }
    for (i, c) in plain.chunks(CHUNK_PLAIN).enumerate() {
        out.extend(seal(key, &place(id, first + i as u64), c));
    }
    out
}

pub fn open_block(key: &Key, id: &[u8; 16], block: u64, sealed: &[u8]) -> Result<Vec<u8>, Broken> {
    let first = block * CHUNKS_PER_BLOCK as u64;
    let mut out = Vec::with_capacity(sealed.len());
    for (i, c) in sealed.chunks(CHUNK).enumerate() {
        out.extend(open(key, &place(id, first + i as u64), c)?);
    }
    Ok(out)
}

/// How long `plain` bytes of a file are once sealed.
pub fn sealed_len(plain: u64) -> u64 {
    plain + plain.div_ceil(CHUNK_PLAIN as u64).max(1) * OVERHEAD as u64
}

/// The one thing that opens a shelf.
#[derive(Clone, Zeroize, ZeroizeOnDrop, PartialEq, Eq)]
pub struct RecoveryKey([u8; 16]);

/// Without I, L, O and U, which are easily misread.
const LETTERS: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";

impl RecoveryKey {
    pub fn new_random() -> RecoveryKey {
        RecoveryKey(random())
    }

    fn check(&self) -> u16 {
        let h = blake3::derive_key("teleshelf v1 recovery key check", &self.0);
        u16::from_le_bytes([h[0], h[1]]) & 0x3ff
    }

    /// Seven groups of four; the last two letters catch typing mistakes.
    pub fn text(&self) -> String {
        let n = u128::from_be_bytes(self.0);
        // 128 bits are 25 letters and 3 bits; the 26th has room for two zeros.
        let mut s: Vec<u8> = (0..26).map(|i| if i < 25 { (n >> (123 - 5 * i)) as usize & 31 } else { ((n << 2) as usize) & 31 }).map(|v| LETTERS[v]).collect();
        let c = self.check() as usize;
        s.extend([LETTERS[c >> 5], LETTERS[c & 31]]);
        s.chunks(4).map(|g| std::str::from_utf8(g).expect("ascii")).collect::<Vec<_>>().join("-")
    }

    pub fn parse(text: &str) -> Option<RecoveryKey> {
        let mut v = Vec::with_capacity(28);
        for c in text.chars().filter(|c| !c.is_whitespace() && *c != '-') {
            let c = match c.to_ascii_uppercase() {
                'O' => '0',
                'I' | 'L' => '1',
                c => c,
            };
            v.push(LETTERS.iter().position(|l| *l as char == c)? as u128);
        }
        if v.len() != 28 || v[25] & 3 != 0 {
            return None;
        }
        let mut n = v[..25].iter().fold(0u128, |n, x| n << 5 | x);
        n = n << 3 | v[25] >> 2;
        let k = RecoveryKey(n.to_be_bytes());
        (k.check() as u128 == v[26] << 5 | v[27]).then_some(k)
    }

    pub fn list_key(&self) -> Key {
        Key(blake3::derive_key("teleshelf v1 file list", &self.0))
    }
    pub fn label_key(&self) -> Key {
        Key(blake3::derive_key("teleshelf v1 labels", &self.0))
    }
    pub fn bytes(&self) -> [u8; 16] {
        self.0
    }
    pub fn from_bytes(b: [u8; 16]) -> RecoveryKey {
        RecoveryKey(b)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recovery_key_survives_being_written_down() {
        for _ in 0..200 {
            let k = RecoveryKey::new_random();
            let t = k.text();
            assert_eq!(t.len(), 34);
            assert!(RecoveryKey::parse(&t) == Some(k.clone()));
            assert!(RecoveryKey::parse(&t.to_lowercase().replace('-', " ").replace('0', "o").replace('1', "l")) == Some(k));
        }
        for edge in [[0; 16], [255; 16]] {
            let k = RecoveryKey::from_bytes(edge);
            assert!(RecoveryKey::parse(&k.text()) == Some(k));
        }
    }

    #[test]
    fn a_mistyped_recovery_key_is_noticed() {
        let mut caught = 0;
        for _ in 0..400 {
            let t = RecoveryKey::new_random().text();
            let at = random::<1>()[0] as usize % 34;
            let mut b = t.clone().into_bytes();
            if b[at] == b'-' {
                caught += 1;
                continue;
            }
            b[at] = if b[at] == b'7' { b'8' } else { b'7' };
            caught += RecoveryKey::parse(std::str::from_utf8(&b).unwrap()).is_none() as u32;
        }
        assert!(caught >= 396, "{caught}");
        assert!(RecoveryKey::parse("").is_none());
        assert!(RecoveryKey::parse("ABCD").is_none());
    }

    #[test]
    fn blocks_open_only_in_their_place() {
        let (k, id) = (Key::new_random(), random());
        for len in [0, 1, CHUNK_PLAIN - 1, CHUNK_PLAIN, CHUNK_PLAIN + 1, BLOCK_PLAIN] {
            let plain: Vec<u8> = (0..len).map(|i| (i * 7) as u8).collect();
            let s = seal_block(&k, &id, 9, &plain);
            assert_eq!(s.len() as u64, sealed_len(len as u64));
            assert!(s.len() <= BLOCK);
            assert_eq!(open_block(&k, &id, 9, &s).unwrap(), plain);
            assert!(open_block(&k, &id, 8, &s).is_err());
            assert!(open_block(&k, &random(), 9, &s).is_err());
            assert!(open_block(&Key::new_random(), &id, 9, &s).is_err());
            let mut bad = s.clone();
            let n = bad.len() - 1;
            bad[n] ^= 1;
            assert!(open_block(&k, &id, 9, &bad).is_err());
        }
        let full = seal_block(&k, &id, 0, &vec![1; BLOCK_PLAIN]);
        assert_eq!(full.len(), BLOCK);
        let mut swapped = full[CHUNK..2 * CHUNK].to_vec();
        swapped.extend_from_slice(&full[..CHUNK]);
        assert!(open_block(&k, &id, 0, &swapped).is_err());
    }
}
