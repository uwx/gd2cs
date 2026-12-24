//! Reads the names used by binary scenes and resources, and rewrites script paths in them.

use std::collections::HashSet;
use std::io::Read;

fn u32_at(bytes: &[u8], at: usize) -> Option<usize> {
    Some(u32::from_le_bytes(bytes.get(at..at + 4)?.try_into().ok()?) as usize)
}

const COMPRESSED: &[u8] = b"RSCC";
const ZSTD: usize = 2;
const BLOCK: usize = 4096;

/// `data` in a `FileAccessCompressed` container.
fn compress(data: &[u8]) -> Vec<u8> {
    let blocks: Vec<Vec<u8>> = (0..data.len() / BLOCK + 1)
        .map(|i| &data[i * BLOCK..data.len().min((i + 1) * BLOCK)])
        .map(|b| ruzstd::encoding::compress_to_vec(b, ruzstd::encoding::CompressionLevel::Fastest))
        .collect();
    let mut out = COMPRESSED.to_vec();
    let header = [ZSTD, BLOCK, data.len()].into_iter().chain(blocks.iter().map(Vec::len));
    header.for_each(|n| out.extend((n as u32).to_le_bytes()));
    blocks.iter().for_each(|b| out.extend(b));
    out.extend(COMPRESSED);
    out
}

/// Contents of a `FileAccessCompressed` container; only its default, zstd, is supported.
fn decompress(bytes: &[u8]) -> Option<Vec<u8>> {
    let (mode, block, total) = (u32_at(bytes, 4)?, u32_at(bytes, 8)?, u32_at(bytes, 12)?);
    if mode != ZSTD || block == 0 {
        return None;
    }
    let blocks = total / block + 1;
    let mut at = 16 + 4 * blocks;
    let mut out = Vec::with_capacity(total);
    for i in 0..blocks {
        let size = u32_at(bytes, 16 + 4 * i)?;
        let mut decoder = ruzstd::decoding::StreamingDecoder::new(bytes.get(at..at + size)?).ok()?;
        decoder.read_to_end(&mut out).ok()?;
        at += size;
    }
    Some(out)
}

pub struct Binary {
    data: Vec<u8>,
    compressed: bool,
}

impl Binary {
    /// `None` if this cannot read the file.
    pub fn read(bytes: &[u8]) -> Option<Binary> {
        match bytes.get(..4)? {
            COMPRESSED => Some(Binary { data: decompress(bytes)?, compressed: true }),
            b"RSRC" => Some(Binary { data: bytes.to_vec(), compressed: false }),
            _ => None,
        }
    }

    /// The file with each `(old, new)` path replaced, and the paths that could not be.
    /// The file stores offsets, so a path cannot become longer.
    pub fn with_paths<'a>(&self, moves: &'a [(String, String)]) -> (Vec<u8>, Vec<&'a (String, String)>) {
        let mut data = self.data.clone();
        let failed = moves.iter().filter(|(old, new)| !replace_path(&mut data, old, new)).collect();
        (if self.compressed { compress(&data) } else { data }, failed)
    }
}

pub struct Names {
    /// `res://` paths.
    pub paths: HashSet<String>,
    /// Everything that could be the name of a member.
    pub identifiers: HashSet<String>,
}

impl Binary {
    pub fn names(&self) -> Names {
        let mut names = Names { paths: HashSet::new(), identifiers: HashSet::new() };
        for text in self.data.split(|b| *b < 0x20 || *b == 0x7f).filter_map(|t| std::str::from_utf8(t).ok()) {
            if let Some(i) = text.find("res://") {
                names.paths.insert(text[i..].to_string());
            } else if !text.is_empty() && text.chars().all(|c| c.is_alphanumeric() || c == '_') {
                names.identifiers.insert(text.to_string());
            }
        }
        names
    }
}

/// Replaces the path `old` in place. Returns whether nothing refers to `old` any more.
fn replace_path(data: &mut [u8], old: &str, new: &str) -> bool {
    // Strings are stored as a length that includes the terminator.
    let mut stored = (old.len() as u32 + 1).to_le_bytes().to_vec();
    stored.extend(old.bytes());
    stored.push(0);
    let mut from = 0;
    while let Some(i) = data[from..].windows(stored.len()).position(|w| w == stored) {
        if new.len() > old.len() {
            return false;
        }
        let at = from + i + 4;
        data[at..at + old.len()].fill(0);
        data[at..at + new.len()].copy_from_slice(new.as_bytes());
        from = at;
    }
    true
}
