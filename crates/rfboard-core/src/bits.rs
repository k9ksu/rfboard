//! Bit packing: the on-air building blocks. PROTOCOL.md, "Bit packing", is the spec.
//!
//! In plain terms: a byte holds 8 bits, but most values need far fewer. A yes/no needs
//! 1 bit, a choice of 5 needs 3, a time of day 11. RFBOARD writes values one after
//! another as a stream of bits and only rounds up to a whole byte at the very end of a
//! message, so nothing is wasted between fields.

/// Writes values as a stream of bits, most significant bit first.
#[derive(Default, Debug, Clone)]
pub struct BitWriter {
    bytes: Vec<u8>,
    nbits: usize,
}

impl BitWriter {
    pub fn new() -> Self {
        Self::default()
    }

    /// Writes the low `n` bits of `v` (n <= 64).
    pub fn bits(&mut self, v: u64, n: u32) {
        for i in (0..n).rev() {
            let bit = (v >> i) & 1;
            if self.nbits % 8 == 0 {
                self.bytes.push(0);
            }
            if bit == 1 {
                let last = self.bytes.len() - 1;
                self.bytes[last] |= 0x80 >> (self.nbits % 8);
            }
            self.nbits += 1;
        }
    }

    pub fn bit(&mut self, b: bool) {
        self.bits(b as u64, 1);
    }

    /// An unsigned number of any size in 4-bit groups, each followed by a "more" bit:
    /// 0-15 take 5 bits, up to 255 take 10, up to 4095 take 15.
    pub fn uvar(&mut self, mut v: u64) {
        let mut groups = vec![];
        loop {
            groups.push(v & 0xF);
            v >>= 4;
            if v == 0 {
                break;
            }
        }
        for (i, g) in groups.iter().enumerate().rev() {
            self.bits(*g, 4);
            self.bit(i != 0);
        }
    }

    /// A signed number: zigzag (0, -1, 1, -2 ...) then `uvar`.
    pub fn svar(&mut self, v: i64) {
        self.uvar(((v << 1) ^ (v >> 63)) as u64);
    }

    /// Raw bytes (no length).
    pub fn raw(&mut self, b: &[u8]) {
        for &x in b {
            self.bits(x as u64, 8);
        }
    }

    pub fn len_bits(&self) -> usize {
        self.nbits
    }

    /// The packed bytes, the last one padded with zero bits.
    pub fn finish(self) -> Vec<u8> {
        self.bytes
    }
}

/// Reads what `BitWriter` wrote. Every read fails cleanly past the end.
pub struct BitReader<'a> {
    bytes: &'a [u8],
    pos: usize,
}

pub type R<T> = Result<T, String>;

impl<'a> BitReader<'a> {
    pub fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, pos: 0 }
    }

    pub fn bits(&mut self, n: u32) -> R<u64> {
        let mut v = 0u64;
        for _ in 0..n {
            let byte = *self.bytes.get(self.pos / 8).ok_or("ran out of bits")?;
            v = (v << 1) | ((byte >> (7 - self.pos % 8)) & 1) as u64;
            self.pos += 1;
        }
        Ok(v)
    }

    pub fn bit(&mut self) -> R<bool> {
        Ok(self.bits(1)? == 1)
    }

    pub fn uvar(&mut self) -> R<u64> {
        let mut v = 0u64;
        for _ in 0..16 {
            v = (v << 4) | self.bits(4)?;
            if !self.bit()? {
                return Ok(v);
            }
        }
        Err("number too long".into())
    }

    pub fn svar(&mut self) -> R<i64> {
        let u = self.uvar()?;
        Ok(((u >> 1) as i64) ^ -((u & 1) as i64))
    }

    pub fn raw(&mut self, n: usize) -> R<Vec<u8>> {
        (0..n).map(|_| self.bits(8).map(|b| b as u8)).collect()
    }

    /// Bits left, counting the padding of the last byte.
    pub fn left(&self) -> usize {
        (self.bytes.len() * 8).saturating_sub(self.pos)
    }
}

/// Bits needed to pick one of `n` choices (0 for a single choice).
pub fn bits_for(n: u64) -> u32 {
    if n <= 1 {
        0
    } else {
        64 - (n - 1).leading_zeros()
    }
}

/// Callsign characters, in code order: A-Z, 0-9, `/` and `-` (38).
const CALL_CHARS: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789/-";

/// Bits a callsign of `len` characters takes after its 4-bit length: ceil(len x log2 38).
fn call_bits(len: usize) -> u32 {
    let mut max: u128 = 1;
    for _ in 0..len {
        max *= 38;
    }
    bits_for(max as u64)
}

/// A callsign (1-12 characters of A-Z, 0-9, `/`, `-`): 4 bits of length, then the
/// call as one base-38 number. K9KSU takes 4 + 27 = 31 bits instead of 40.
pub fn put_call(w: &mut BitWriter, call: &str) -> R<()> {
    let call = call.to_ascii_uppercase();
    if call.is_empty() || call.len() > 12 {
        return Err(format!("callsign '{call}' must be 1-12 characters"));
    }
    let mut v: u64 = 0;
    for c in call.bytes() {
        let i = CALL_CHARS.iter().position(|&x| x == c).ok_or(format!("'{}' can't be in a callsign", c as char))?;
        v = v * 38 + i as u64;
    }
    w.bits(call.len() as u64, 4);
    w.bits(v, call_bits(call.len()));
    Ok(())
}

pub fn get_call(r: &mut BitReader) -> R<String> {
    let len = r.bits(4)? as usize;
    if len == 0 {
        return Err("empty callsign".into());
    }
    let mut v = r.bits(call_bits(len))?;
    let mut out = vec![0u8; len];
    for i in (0..len).rev() {
        out[i] = CALL_CHARS[(v % 38) as usize];
        v /= 38;
    }
    Ok(String::from_utf8(out).unwrap())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips() {
        let mut w = BitWriter::new();
        w.bits(5, 3);
        w.uvar(0);
        w.uvar(15);
        w.uvar(16);
        w.uvar(1_000_000);
        w.svar(-3);
        w.svar(7);
        w.bit(true);
        put_call(&mut w, "K9KSU").unwrap();
        put_call(&mut w, "VE3/W1AW-12").unwrap();
        let b = w.finish();
        let mut r = BitReader::new(&b);
        assert_eq!(r.bits(3).unwrap(), 5);
        assert_eq!(r.uvar().unwrap(), 0);
        assert_eq!(r.uvar().unwrap(), 15);
        assert_eq!(r.uvar().unwrap(), 16);
        assert_eq!(r.uvar().unwrap(), 1_000_000);
        assert_eq!(r.svar().unwrap(), -3);
        assert_eq!(r.svar().unwrap(), 7);
        assert!(r.bit().unwrap());
        assert_eq!(get_call(&mut r).unwrap(), "K9KSU");
        assert_eq!(get_call(&mut r).unwrap(), "VE3/W1AW-12");
    }

    #[test]
    fn sizes() {
        let mut w = BitWriter::new();
        w.uvar(15);
        assert_eq!(w.len_bits(), 5);
        let mut w = BitWriter::new();
        w.uvar(255);
        assert_eq!(w.len_bits(), 10);
        let mut w = BitWriter::new();
        put_call(&mut w, "K9KSU").unwrap();
        assert_eq!(w.len_bits(), 31);
        assert_eq!(bits_for(5), 3);
        assert_eq!(bits_for(2), 1);
        assert_eq!(bits_for(1), 0);
    }

    #[test]
    fn short_input_fails() {
        let mut r = BitReader::new(&[0xFF]);
        assert!(r.uvar().is_err());
    }
}
