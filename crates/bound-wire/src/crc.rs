//! CRC-32, as ZIP uses it. It finds damage, and says nothing about who wrote something.

/// `TABLES[n][byte]` is the checksum of `byte` with `n` zero bytes after it.
static TABLES: [[u32; 256]; 8] = tables();

#[expect(clippy::indexing_slicing, reason = "checked while compiling")]
const fn tables() -> [[u32; 256]; 8] {
    let mut tables = [[0; 256]; 8];
    let mut byte = 0;
    while byte < 256 {
        let mut value = byte as u32;
        let mut bit = 0;
        while bit < 8 {
            value = value >> 1 ^ if value & 1 == 1 { 0xedb8_8320 } else { 0 };
            bit += 1;
        }
        tables[0][byte] = value;
        byte += 1;
    }
    let mut n = 1;
    while n < 8 {
        byte = 0;
        while byte < 256 {
            let before = tables[n - 1][byte];
            tables[n][byte] = before >> 8 ^ tables[0][(before & 0xff) as usize];
            byte += 1;
        }
        n += 1;
    }
    tables
}

/// The checksum of what was added so far.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Crc32(u32);

impl Crc32 {
    pub(crate) fn of(bytes: &[u8]) -> u32 {
        let mut crc = Self::default();
        crc.add(bytes);
        crc.value()
    }

    /// Takes eight bytes at a time, which is several times faster than one.
    #[expect(clippy::indexing_slicing, reason = "a byte is always in a table of 256")]
    pub(crate) fn add(&mut self, bytes: &[u8]) {
        let mut value = !self.0;
        let (eights, rest) = bytes.as_chunks::<8>();
        for eight in eights {
            let [a, b, c, d, e, f, g, h] = (u64::from_le_bytes(*eight) ^ u64::from(value)).to_le_bytes().map(usize::from);
            value = TABLES[7][a] ^ TABLES[6][b] ^ TABLES[5][c] ^ TABLES[4][d] ^ TABLES[3][e] ^ TABLES[2][f] ^ TABLES[1][g] ^ TABLES[0][h];
        }
        for byte in rest {
            value = value >> 8 ^ TABLES[0][usize::from(value as u8 ^ byte)];
        }
        self.0 = !value;
    }

    pub(crate) fn value(self) -> u32 {
        self.0
    }
}

#[cfg(test)]
mod tests {
    use super::Crc32;

    #[test]
    fn matches_the_known_values() {
        assert_eq!(Crc32::of(b""), 0);
        assert_eq!(Crc32::of(b"123456789"), 0xcbf4_3926);
        assert_eq!(Crc32::of(&[0; 32]), 0x190a_55ad);
        let text = b"The quick brown fox jumps over the lazy dog";
        for cut in 0..text.len() {
            let mut crc = Crc32::default();
            let (first, second) = text.split_at(cut);
            crc.add(first);
            crc.add(second);
            assert_eq!(crc.value(), 0x414f_a339);
        }
    }
}
