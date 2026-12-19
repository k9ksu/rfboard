//! Free-text fields: the one place RFBOARD sends characters. PROTOCOL.md, "Text".
//!
//! In plain terms: names, subjects and message bodies can't be turned into a few
//! bits, so they go through RFCHAT's compressor, which squeezes typical ham-radio
//! English to about a third of its size. Anything it can't handle (accents, emoji)
//! goes as plain UTF-8.
//!
//! On air: `uvar(len << 1 | compressed)` then `len` bytes. Compressed bytes are an
//! RFCHAT compressed line (first byte 0xF0 + model id) of `~` + the text, with each
//! line break written as `~`.

use crate::bits::{BitReader, BitWriter, R};
use crate::compress;

/// Longest text field, in characters.
pub const MAX_TEXT: usize = 8000;

fn compressed(text: &str) -> Option<Vec<u8>> {
    if text.contains('~') || !text.bytes().all(|b| b == b'\n' || (0x20..0x7F).contains(&b)) {
        return None;
    }
    let line = format!("~{}", text.replace('\n', "~"));
    compress::encode(&line).filter(|c| c.len() < text.len())
}

pub fn put_text(w: &mut BitWriter, text: &str) {
    let text = text.replace("\r\n", "\n");
    let text: String = text.chars().take(MAX_TEXT).collect();
    match compressed(&text) {
        Some(c) => {
            w.uvar(((c.len() as u64) << 1) | 1);
            w.raw(&c);
        }
        None => {
            w.uvar((text.len() as u64) << 1);
            w.raw(text.as_bytes());
        }
    }
}

pub fn get_text(r: &mut BitReader) -> R<String> {
    let head = r.uvar()?;
    let len = (head >> 1) as usize;
    if len > MAX_TEXT * 4 {
        return Err("text too long".into());
    }
    let bytes = r.raw(len)?;
    if head & 1 == 1 {
        let line = compress::decode(&bytes)?;
        Ok(line.trim_start_matches('~').to_string().replace('~', "\n"))
    } else {
        String::from_utf8(bytes).map_err(|_| "text is not UTF-8".into())
    }
}

/// Bytes `text` takes on air (whole bytes, rounded up).
pub fn text_bytes(text: &str) -> usize {
    let mut w = BitWriter::new();
    put_text(&mut w, text);
    w.finish().len()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rt(s: &str) -> (String, usize) {
        let mut w = BitWriter::new();
        put_text(&mut w, s);
        let b = w.finish();
        let n = b.len();
        (get_text(&mut BitReader::new(&b)).unwrap(), n)
    }

    #[test]
    fn round_trip_and_shrink() {
        let s = "Net tonight at 8 pm on 3.940, all stations welcome.\nNet control K9KSU. 73";
        let (back, n) = rt(s);
        assert_eq!(back, s);
        assert!(n < s.len() * 3 / 4, "{n} of {}", s.len());
        assert_eq!(rt("café ☕").0, "café ☕");
        assert_eq!(rt("a ~ tilde").0, "a ~ tilde");
        assert_eq!(rt("").0, "");
    }
}
