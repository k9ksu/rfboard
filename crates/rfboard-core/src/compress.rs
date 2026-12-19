//! Copied from RFCHAT (k9ksu/rfchat, crates/rfchat-core/src/compress.rs, 0.25.0) with its frozen
//! model 1. RFCHAT PROTOCOL.md, "Compression", is the spec. RFBOARD uses it for free-text fields
//! (see text.rs). Only change: the decoder limit is 8192 characters, not 400.
//!
//! A frame line (printable ASCII) is coded with a fixed character model and an
//! arithmetic coder. The model holds, for every context of up to three previous
//! characters seen in training chat, how often each character followed it. Coding a
//! character costs about -log2(its probability) bits, so common words and frame
//! layouts shrink to 2-3 bits a character while anything unexpected still codes.
//!
//! Models are numbered and never change once released: every receiver must decode
//! exactly what every sender coded. A compressed frame starts with one byte,
//! `0xF0 + model id`, which can't be the start of a plain frame (`~`, 0x7E).
//! All arithmetic is integer, so every platform codes the same bytes.

use std::collections::HashMap;
use std::sync::OnceLock;

/// Characters looked back at when predicting the next one.
pub const ORDER: usize = 3;
/// Symbols: 0 is END (also the padding before the first character), 1-95 are the
/// bytes 0x20-0x7E.
const SYMBOLS: usize = 96;
const END: u8 = 0;
/// First byte of a compressed frame: MARK + model id (1-14). 0xFF is reserved.
pub const MARK: u8 = 0xF0;
/// First byte of a compressed frame without its sender's callsign (MARK_NOCALL + model
/// id): the receiver takes the sender from Data2G's report of the burst's control.
pub const MARK_NOCALL: u8 = 0xE0;
/// Longest frame a decoder will produce (protocol::MAX_FRAME).
const MAX_OUT: usize = 8192;

/// Model 1: trained on models/chat-1-corpus.txt (see models/make_corpus.py). Frozen.
static MODEL_1: &[u8] = include_bytes!("../models/chat-1.model");
/// The model new frames are sent with.
pub const SEND_MODEL: u8 = 1;

/// A trained character model: per order, context -> (symbol, count) pairs.
pub struct Model {
    pub id: u8,
    tables: [HashMap<u32, Vec<(u8, u16)>>; ORDER + 1],
}

fn sym_of(b: u8) -> Option<u8> {
    (0x20..=0x7E).contains(&b).then(|| b - 0x1F)
}

/// Context key: the last `k` symbols, oldest first, as a base-96 number.
fn key(hist: &[u8; ORDER], k: usize) -> u32 {
    hist[ORDER - k..].iter().fold(0u32, |a, &s| a * SYMBOLS as u32 + s as u32)
}

impl Model {
    /// Counts every context in groups of frame lines (each starting with `~`), each
    /// line counting `weight` times. A context whose largest count doesn't fit 16 bits
    /// has all its counts scaled down (rounding up, so none becomes 0).
    pub fn train(id: u8, groups: &[(Vec<String>, u64)]) -> Model {
        let mut counts: [HashMap<u32, HashMap<u8, u64>>; ORDER + 1] = Default::default();
        for (lines, weight) in groups {
            for line in lines {
                let Some(syms) = symbols(line) else { continue };
                let mut hist = [END; ORDER];
                for s in syms.into_iter().chain([END]) {
                    for (k, table) in counts.iter_mut().enumerate() {
                        *table.entry(key(&hist, k)).or_default().entry(s).or_default() += weight;
                    }
                    hist.rotate_left(1);
                    hist[ORDER - 1] = s;
                }
            }
        }
        let tables = counts.map(|t| {
            t.into_iter()
                .map(|(k, m)| {
                    let max = m.values().copied().max().unwrap_or(1);
                    let div = max.div_ceil(u16::MAX as u64).max(1);
                    let mut v: Vec<(u8, u16)> = m.into_iter().map(|(s, c)| (s, c.div_ceil(div) as u16)).collect();
                    v.sort_unstable();
                    (k, v)
                })
                .collect()
        });
        Model { id, tables }
    }

    /// The model file: "RFCZ", format 1, id, order, then per order k = 0..=ORDER the
    /// number of contexts (u32) and for each, in key order: its k symbols, the number of
    /// entries (u8), and per entry the symbol (u8) and count (u16). Little-endian.
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut out = b"RFCZ".to_vec();
        out.extend([1, self.id, ORDER as u8]);
        for (k, table) in self.tables.iter().enumerate() {
            let mut keys: Vec<&u32> = table.keys().collect();
            keys.sort_unstable();
            out.extend((keys.len() as u32).to_le_bytes());
            for kk in keys {
                let mut ctx = vec![0u8; k];
                let mut n = *kk;
                for i in (0..k).rev() {
                    ctx[i] = (n % SYMBOLS as u32) as u8;
                    n /= SYMBOLS as u32;
                }
                out.extend(ctx);
                let v = &table[kk];
                out.push(v.len() as u8);
                for (s, c) in v {
                    out.push(*s);
                    out.extend(c.to_le_bytes());
                }
            }
        }
        out
    }

    pub fn from_bytes(b: &[u8]) -> Result<Model, String> {
        let bad = || "not an RFCHAT compression model".to_string();
        if b.len() < 7 || &b[..4] != b"RFCZ" || b[4] != 1 || b[6] as usize != ORDER {
            return Err(bad());
        }
        let id = b[5];
        let mut at = 7;
        let mut take = |n: usize| -> Result<&[u8], String> {
            let s = b.get(at..at + n).ok_or_else(bad)?;
            at += n;
            Ok(s)
        };
        let mut tables: [HashMap<u32, Vec<(u8, u16)>>; ORDER + 1] = Default::default();
        for (k, table) in tables.iter_mut().enumerate() {
            let n = u32::from_le_bytes(take(4)?.try_into().unwrap());
            for _ in 0..n {
                let ctx = take(k)?;
                if ctx.iter().any(|&s| s as usize >= SYMBOLS) {
                    return Err(bad());
                }
                let kk = ctx.iter().fold(0u32, |a, &s| a * SYMBOLS as u32 + s as u32);
                let m = take(1)?[0] as usize;
                let mut v = Vec::with_capacity(m);
                for _ in 0..m {
                    let e = take(3)?;
                    if e[0] as usize >= SYMBOLS {
                        return Err(bad());
                    }
                    v.push((e[0], u16::from_le_bytes([e[1], e[2]])));
                }
                table.insert(kk, v);
            }
        }
        Ok(Model { id, tables })
    }

    /// Integer frequencies of every symbol after `hist`: interpolated absolute
    /// discounting (discount 3/4) from a flat start through orders 0..=ORDER, in 32-bit
    /// fixed point, then each probability's top 16 bits plus 1 (so nothing is impossible).
    fn freqs(&self, hist: &[u8; ORDER]) -> [u32; SYMBOLS] {
        const ONE: u64 = 1 << 32;
        let mut p = [ONE / SYMBOLS as u64; SYMBOLS];
        for k in 0..=ORDER {
            let Some(v) = self.tables[k].get(&key(hist, k)) else { continue };
            let n: u64 = v.iter().map(|e| e.1 as u64).sum();
            let u = v.iter().filter(|e| e.1 > 0).count() as u64;
            if n == 0 {
                continue;
            }
            let mut c = [0u64; SYMBOLS];
            for (s, cnt) in v {
                c[*s as usize] = *cnt as u64;
            }
            for s in 0..SYMBOLS {
                let own = if c[s] > 0 { 4 * c[s] - 3 } else { 0 };
                p[s] = (own * ONE + 3 * u * p[s]) / (4 * n);
            }
        }
        let mut f = [0u32; SYMBOLS];
        for s in 0..SYMBOLS {
            f[s] = (p[s] >> 16) as u32 + 1;
        }
        f
    }
}

fn symbols(line: &str) -> Option<Vec<u8>> {
    line.strip_prefix('~')?.bytes().map(sym_of).collect()
}

fn model(id: u8) -> Option<&'static Model> {
    static M1: OnceLock<Model> = OnceLock::new();
    match id {
        1 => Some(M1.get_or_init(|| Model::from_bytes(MODEL_1).expect("built-in model 1"))),
        _ => None,
    }
}

// Arithmetic coder (Witten, Neal and Cleary, 1987), 32-bit, bit by bit.
const TOP: u64 = 0xFFFF_FFFF;
const HALF: u64 = 1 << 31;
const QUARTER: u64 = 1 << 30;

struct BitOut {
    bytes: Vec<u8>,
    n: u32,
}
impl BitOut {
    fn put(&mut self, bit: bool) {
        if self.n.is_multiple_of(8) {
            self.bytes.push(0);
        }
        if bit {
            *self.bytes.last_mut().unwrap() |= 0x80 >> (self.n % 8);
        }
        self.n += 1;
    }
    fn put_pending(&mut self, bit: bool, pending: &mut u32) {
        self.put(bit);
        for _ in 0..*pending {
            self.put(!bit);
        }
        *pending = 0;
    }
}

/// Codes a frame line with model `id`. None if the line isn't printable ASCII starting
/// with `~`, or there is no such model.
pub fn encode_with(line: &str, id: u8) -> Option<Vec<u8>> {
    code(line, MARK + id, id)
}

/// `line` without its sender's callsign (`~P K9KSU 1Z hi` -> `~P 1Z hi`), and the call.
pub fn strip_call(line: &str) -> Option<(String, &str)> {
    let rest = line.strip_prefix('~')?;
    let (t, after) = rest.split_at_checked(1)?;
    let after = after.strip_prefix(' ')?;
    let (call, tail) = after.split_once(' ').unwrap_or((after, ""));
    if !crate::call::is_call(call) {
        return None;
    }
    Some((if tail.is_empty() { format!("~{t}") } else { format!("~{t} {tail}") }, call))
}

/// `strip_call` backwards.
pub fn insert_call(stripped: &str, call: &str) -> Option<String> {
    let rest = stripped.strip_prefix('~')?;
    let (t, after) = rest.split_at_checked(1)?;
    Some(match after.strip_prefix(' ') {
        Some(tail) => format!("~{t} {call} {tail}"),
        None if after.is_empty() => format!("~{t} {call}"),
        None => return None,
    })
}

/// Codes a frame line without its callsign (model `SEND_MODEL`). Only when the call
/// is `sender`'s, the station keying the burst: a catch-up fill of someone else's post
/// keeps the author's call.
pub fn encode_nocall(line: &str, sender: &str) -> Option<Vec<u8>> {
    let (stripped, call) = strip_call(line)?;
    if call != sender {
        return None;
    }
    code(&stripped, MARK_NOCALL + SEND_MODEL, SEND_MODEL)
}

fn code(line: &str, first: u8, id: u8) -> Option<Vec<u8>> {
    let m = model(id)?;
    let syms = symbols(line)?;
    let mut out = BitOut { bytes: vec![first], n: 8 };
    let (mut low, mut high, mut pending) = (0u64, TOP, 0u32);
    let mut hist = [END; ORDER];
    for s in syms.into_iter().chain([END]) {
        let f = m.freqs(&hist);
        let total: u64 = f.iter().map(|&x| x as u64).sum();
        let cum_lo: u64 = f[..s as usize].iter().map(|&x| x as u64).sum();
        let cum_hi = cum_lo + f[s as usize] as u64;
        let range = high - low + 1;
        high = low + range * cum_hi / total - 1;
        low += range * cum_lo / total;
        loop {
            if high < HALF {
                out.put_pending(false, &mut pending);
            } else if low >= HALF {
                out.put_pending(true, &mut pending);
                low -= HALF;
                high -= HALF;
            } else if low >= QUARTER && high < 3 * QUARTER {
                pending += 1;
                low -= QUARTER;
                high -= QUARTER;
            } else {
                break;
            }
            low *= 2;
            high = high * 2 + 1;
        }
        hist.rotate_left(1);
        hist[ORDER - 1] = s;
    }
    pending += 1;
    out.put_pending(low >= QUARTER, &mut pending);
    Some(out.bytes)
}

/// Codes a frame line with the current sending model.
pub fn encode(line: &str) -> Option<Vec<u8>> {
    encode_with(line, SEND_MODEL)
}

/// True if `data` is a compressed frame (whatever its model, with or without the call).
pub fn is_compressed(data: &[u8]) -> bool {
    data.first().is_some_and(|&b| (b > MARK && b < 0xFF) || (b > MARK_NOCALL && b < MARK))
}

/// Decodes a compressed frame that carries its sender's call back to its line.
pub fn decode(data: &[u8]) -> Result<String, String> {
    decode_from(data, None)
}

/// Decodes a compressed frame back to its line (with the leading `~`). A frame without
/// its sender's call takes `from`, the sender Data2G reported for the burst; without
/// one it can't be read.
pub fn decode_from(data: &[u8], from: Option<&str>) -> Result<String, String> {
    if !is_compressed(data) {
        return Err("not a compressed frame".into());
    }
    if data[0] < MARK {
        let call = from.filter(|c| crate::call::is_call(c)).ok_or("no sender for a frame without its callsign (the burst's control was lost)")?;
        let line = uncode(&data[1..], data[0] - MARK_NOCALL)?;
        return insert_call(&line, call).ok_or_else(|| "corrupt compressed frame".into());
    }
    uncode(&data[1..], data[0] - MARK)
}

fn uncode(body: &[u8], id: u8) -> Result<String, String> {
    let m = model(id).ok_or_else(|| format!("compressed with model {id}, which this version doesn't have"))?;
    let bit = |i: usize| -> u64 { body.get(i / 8).map_or(0, |b| ((b >> (7 - i % 8)) & 1) as u64) };
    let mut next = 0usize;
    let mut value = 0u64;
    for _ in 0..32 {
        value = value * 2 + bit(next);
        next += 1;
    }
    let (mut low, mut high) = (0u64, TOP);
    let mut hist = [END; ORDER];
    let mut out = String::from("~");
    loop {
        let f = m.freqs(&hist);
        let total: u64 = f.iter().map(|&x| x as u64).sum();
        let range = high - low + 1;
        let scaled = ((value - low + 1) * total - 1) / range;
        let (mut s, mut cum) = (0usize, 0u64);
        while cum + f[s] as u64 <= scaled {
            cum += f[s] as u64;
            s += 1;
            if s == SYMBOLS {
                return Err("corrupt compressed frame".into());
            }
        }
        high = low + range * (cum + f[s] as u64) / total - 1;
        low += range * cum / total;
        loop {
            if high < HALF {
            } else if low >= HALF {
                low -= HALF;
                high -= HALF;
                value -= HALF;
            } else if low >= QUARTER && high < 3 * QUARTER {
                low -= QUARTER;
                high -= QUARTER;
                value -= QUARTER;
            } else {
                break;
            }
            low *= 2;
            high = high * 2 + 1;
            value = value * 2 + bit(next);
            next += 1;
        }
        if s as u8 == END {
            return Ok(out);
        }
        if out.len() >= MAX_OUT || next > body.len() * 8 + 64 {
            return Err("corrupt compressed frame".into());
        }
        out.push((s as u8 + 0x1F) as char);
        hist.rotate_left(1);
        hist[ORDER - 1] = s as u8;
    }
}

/// The bytes that go on air for `line`: compressed when `compress` and that is shorter,
/// else the line itself. With `sender` (our call, while every station reads Data2G's
/// sender reports), a frame carrying that call is compressed without it.
pub fn wire(line: &str, compress: bool, sender: Option<&str>) -> Vec<u8> {
    if compress {
        let c = sender.and_then(|s| encode_nocall(line, s)).or_else(|| encode(line));
        if let Some(c) = c.filter(|c| c.len() < line.len()) {
            return c;
        }
    }
    line.as_bytes().to_vec()
}

/// Length of `wire(line, compress, sender)`.
pub fn wire_len(line: &str, compress: bool, sender: Option<&str>) -> usize {
    wire(line, compress, sender).len()
}

