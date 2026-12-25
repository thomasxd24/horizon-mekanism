//! Whether a hardcore player was just saved by a totem of undying, which `mekanism:damage` counts
//! as a kill (`TileEntityBasicLaser`, `RadiationEntity`: the `used` statistic of the totem went
//! up in a hardcore world).
//!
//! Horizon doesn't say whether a world is hardcore, so its `level.dat` is read, and only once a
//! totem was used. The game saves that file gzipped; the port has no dependencies, so the small
//! inflate below reads it.

use mod_api::{Compound, ServerHost, StatType, Tag};

const TOTEM: &str = "minecraft:totem_of_undying";
/// The most `level.dat` may unpack to.
const LIMIT: usize = 32 << 20;

/// How many totems `player` has used.
pub fn totems(host: &dyn ServerHost, player: u128) -> Option<i32> {
    host.player(player)?.stat(host, StatType::Used, TOTEM)
}

/// Whether `player` used a totem since they had used `before`, in a hardcore world.
pub fn totem_used(host: &dyn ServerHost, player: u128, before: Option<i32>) -> bool {
    before.zip(totems(host, player)).is_some_and(|(before, now)| before < now) && is_hardcore(host)
}

fn is_hardcore(host: &dyn ServerHost) -> bool {
    host.world_dir().and_then(|dir| std::fs::read(dir.join("level.dat")).ok()).and_then(|bytes| saved_hardcore(&bytes)).unwrap_or(false)
}

/// The hardcore flag of a gzipped `level.dat`.
fn saved_hardcore(file: &[u8]) -> Option<bool> {
    let raw = gunzip(file)?;
    // A file's root has a name between its type and its payload; a network root has none.
    let (&kind, rest) = raw.split_first()?;
    let name = usize::from(u16::from_be_bytes([*rest.first()?, *rest.get(1)?]));
    let mut root = vec![kind];
    root.extend_from_slice(rest.get(2 + name..)?);
    let (Tag::Compound(root), _) = Tag::from_network_bytes(&root, Some(8 * LIMIT as u64)).ok()? else { return None };
    match root.get(&"Data".into()) {
        Some(Tag::Compound(data)) => flag(data),
        _ => None,
    }
}

/// `hardcore` of a world's `Data`: in `difficulty_settings`, or beside it in older saves.
fn flag(data: &Compound) -> Option<bool> {
    let of = |c: &Compound| match c.get(&"hardcore".into()) {
        Some(Tag::Byte(b)) => Some(*b != 0),
        _ => None,
    };
    match data.get(&"difficulty_settings".into()) {
        Some(Tag::Compound(settings)) => of(settings).or_else(|| of(data)),
        _ => of(data),
    }
}

/// The contents of a gzip file (RFC 1952), its checksum unread.
fn gunzip(file: &[u8]) -> Option<Vec<u8>> {
    if file.get(..3)? != [0x1F, 0x8B, 8] {
        return None;
    }
    let flags = *file.get(3)?;
    let mut at = 10_usize;
    if flags & 4 != 0 {
        at += 2 + usize::from(u16::from_le_bytes([*file.get(at)?, *file.get(at + 1)?]));
    }
    // The file's name and comment, each ended by a zero.
    for bit in [8, 16] {
        if flags & bit != 0 {
            at += file.get(at..)?.iter().position(|b| *b == 0)? + 1;
        }
    }
    if flags & 2 != 0 {
        at += 2;
    }
    inflate(file.get(at..)?)
}

struct Bits<'a> {
    data: &'a [u8],
    /// The next bit.
    at: usize,
}

impl Bits<'_> {
    fn take(&mut self, n: usize) -> Option<usize> {
        let mut out = 0;
        for i in 0..n {
            let byte = *self.data.get(self.at / 8)?;
            out |= usize::from((byte >> (self.at % 8)) & 1) << i;
            self.at += 1;
        }
        Some(out)
    }
}

/// A canonical Huffman code: how many codes each length has, and the symbols in code order.
struct Huffman {
    counts: [usize; 16],
    symbols: Vec<usize>,
}

impl Huffman {
    fn new(lengths: &[usize]) -> Self {
        let mut counts = [0; 16];
        let mut symbols = Vec::new();
        for (length, count) in counts.iter_mut().enumerate().skip(1) {
            let before = symbols.len();
            symbols.extend(lengths.iter().enumerate().filter(|(_, l)| **l == length).map(|(symbol, _)| symbol));
            *count = symbols.len() - before;
        }
        Huffman { counts, symbols }
    }

    fn read(&self, bits: &mut Bits<'_>) -> Option<usize> {
        let (mut code, mut first, mut index) = (0_usize, 0_usize, 0_usize);
        for count in &self.counts[1..] {
            code |= bits.take(1)?;
            if code < first + count {
                return self.symbols.get(index + code.checked_sub(first)?).copied();
            }
            index += count;
            first = (first + count) << 1;
            code <<= 1;
        }
        None
    }
}

/// Unpacks a deflate stream (RFC 1951).
fn inflate(data: &[u8]) -> Option<Vec<u8>> {
    let mut bits = Bits { data, at: 0 };
    let mut out = Vec::new();
    loop {
        let last = bits.take(1)? == 1;
        match bits.take(2)? {
            0 => {
                let start = bits.at.div_ceil(8);
                let length = usize::from(u16::from_le_bytes([*data.get(start)?, *data.get(start + 1)?]));
                out.extend_from_slice(data.get(start + 4..start + 4 + length)?);
                bits.at = (start + 4 + length) * 8;
            }
            1 => {
                let mut lengths = [8; 288];
                lengths[144..256].fill(9);
                lengths[256..280].fill(7);
                block(&mut bits, &mut out, &Huffman::new(&lengths), &Huffman::new(&[5; 30]))?;
            }
            2 => {
                let (literals, distances) = tables(&mut bits)?;
                block(&mut bits, &mut out, &literals, &distances)?;
            }
            _ => return None,
        }
        if out.len() > LIMIT {
            return None;
        }
        if last {
            return Some(out);
        }
    }
}

/// The two codes a dynamic block starts with.
fn tables(bits: &mut Bits<'_>) -> Option<(Huffman, Huffman)> {
    const ORDER: [usize; 19] = [16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15];
    let literals = bits.take(5)? + 257;
    let distances = bits.take(5)? + 1;
    let given = bits.take(4)? + 4;
    let mut lengths = [0; 19];
    for place in ORDER.into_iter().take(given) {
        lengths[place] = bits.take(3)?;
    }
    let code = Huffman::new(&lengths);
    let mut all: Vec<usize> = Vec::new();
    while all.len() < literals + distances {
        let (value, times) = match code.read(bits)? {
            16 => (*all.last()?, 3 + bits.take(2)?),
            17 => (0, 3 + bits.take(3)?),
            18 => (0, 11 + bits.take(7)?),
            length => (length, 1),
        };
        all.extend(std::iter::repeat_n(value, times));
    }
    Some((Huffman::new(&all[..literals]), Huffman::new(all.get(literals..literals + distances)?)))
}

/// A compressed block's literals and copies, up to its end.
fn block(bits: &mut Bits<'_>, out: &mut Vec<u8>, literals: &Huffman, distances: &Huffman) -> Option<()> {
    const LENGTHS: [usize; 29] = [3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115, 131, 163, 195, 227, 258];
    loop {
        let symbol = literals.read(bits)?;
        if symbol < 256 {
            out.push(symbol as u8);
        } else if symbol == 256 {
            return Some(());
        } else {
            let i = symbol - 257;
            let extra = if (8..28).contains(&i) { i / 4 - 1 } else { 0 };
            let length = LENGTHS.get(i)? + bits.take(extra)?;
            let i = distances.read(bits)?;
            let distance = if i < 4 { i + 1 } else { ((2 + i % 2) << (i / 2 - 1)) + 1 + bits.take(i / 2 - 1)? };
            let from = out.len().checked_sub(distance)?;
            for at in from..from + length {
                out.push(out[at]);
            }
        }
        if out.len() > LIMIT {
            return None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deflate_streams_unpack() {
        // Ten `a` in a fixed block, then a stored block.
        assert_eq!(inflate(&[0x4B, 0x4C, 0x84, 0x01, 0x00]).as_deref(), Some(&b"aaaaaaaaaa"[..]));
        assert_eq!(inflate(&[1, 2, 0, 0xFD, 0xFF, b'h', b'i']).as_deref(), Some(&b"hi"[..]));
        assert_eq!(inflate(&[0x4B]), None, "cut short");
    }

    #[test]
    fn level_dat_says_whether_the_world_is_hardcore() {
        let file = |hardcore: u8| {
            // `{Data: {hardcore: <byte>}}`, stored in a gzip file.
            let mut nbt = vec![10, 0, 0, 10, 0, 4];
            nbt.extend(b"Data");
            nbt.extend([1, 0, 8]);
            nbt.extend(b"hardcore");
            nbt.extend([hardcore, 0, 0]);
            let mut file = vec![0x1F, 0x8B, 8, 0, 0, 0, 0, 0, 0, 0, 1, nbt.len() as u8, 0, !(nbt.len() as u8), 0xFF];
            file.extend(nbt);
            file
        };
        assert_eq!(saved_hardcore(&file(1)), Some(true));
        assert_eq!(saved_hardcore(&file(0)), Some(false));
        assert_eq!(saved_hardcore(b"nothing"), None);
        let mut settings = Compound::new();
        settings.insert("hardcore".into(), Tag::Byte(1));
        let mut data = Compound::new();
        data.insert("difficulty_settings".into(), Tag::Compound(settings));
        assert_eq!(flag(&data), Some(true));
        assert_eq!(flag(&Compound::new()), None);
    }
}
