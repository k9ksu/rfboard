//! Login codes from an authenticator app (TOTP, RFC 6238). PROTOCOL.md, "Login".
//!
//! In plain terms: when the sysop approves you, the BBS makes a secret and shows it as
//! a QR code, which the sysop emails to you. You scan it once with an authenticator app
//! (Google Authenticator, Microsoft Authenticator, Aegis...). From then on the app
//! shows a new 6-digit code every 30 seconds, worked out from the secret and the clock.
//! The BBS works out the same code, so typing it proves you hold the secret, and the
//! secret itself never goes on the air. Both clocks must be within about 30 seconds;
//! setting the PC clock by hand from WWV is fine.
//!
//! Settings are the authenticator defaults: SHA-1, 6 digits, 30-second steps, a
//! 20-byte secret. The BBS accepts the step before and after the current one and
//! never accepts the same step twice for a callsign.

use hmac::{Hmac, Mac};
use sha1::Sha1;

pub const STEP_S: i64 = 30;
pub const DIGITS: u32 = 6;

/// A new 20-byte secret.
pub fn new_secret() -> Vec<u8> {
    let mut s = vec![0u8; 20];
    getrandom::fill(&mut s).expect("random numbers");
    s
}

/// The code for time step `step` (unix seconds / 30).
pub fn code_at(secret: &[u8], step: i64) -> u32 {
    let mut mac = Hmac::<Sha1>::new_from_slice(secret).expect("any key length");
    mac.update(&(step as u64).to_be_bytes());
    let h = mac.finalize().into_bytes();
    let off = (h[19] & 0x0F) as usize;
    let bin = ((h[off] as u32 & 0x7F) << 24) | ((h[off + 1] as u32) << 16) | ((h[off + 2] as u32) << 8) | h[off + 3] as u32;
    bin % 10u32.pow(DIGITS)
}

pub fn step_of(unix: i64) -> i64 {
    unix.div_euclid(STEP_S)
}

/// Checks `code` at time `now`. Returns the step it matched, which must be later than
/// `last_used` (the step of this callsign's last good login), so a code heard on the
/// air can't be used again.
pub fn verify(secret: &[u8], code: u32, now: i64, last_used: i64) -> Option<i64> {
    let s = step_of(now);
    [s - 1, s, s + 1].into_iter().find(|&st| st > last_used && code_at(secret, st) == code)
}

/// Seconds until the current code changes.
pub fn seconds_left(now: i64) -> i64 {
    STEP_S - now.rem_euclid(STEP_S)
}

const B32: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";

pub fn base32(data: &[u8]) -> String {
    let mut out = String::new();
    let (mut buf, mut bits) = (0u32, 0);
    for &b in data {
        buf = (buf << 8) | b as u32;
        bits += 8;
        while bits >= 5 {
            out.push(B32[((buf >> (bits - 5)) & 31) as usize] as char);
            bits -= 5;
        }
    }
    if bits > 0 {
        out.push(B32[((buf << (5 - bits)) & 31) as usize] as char);
    }
    out
}

fn uri_escape(s: &str) -> String {
    s.bytes()
        .map(|b| if b.is_ascii_alphanumeric() || b"-._~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") })
        .collect()
}

/// The otpauth:// link an authenticator app reads from the QR code.
pub fn otpauth_uri(secret: &[u8], bbs: &str, call: &str) -> String {
    let issuer = format!("RFBOARD {bbs}");
    format!(
        "otpauth://totp/{}:{}?secret={}&issuer={}&algorithm=SHA1&digits={DIGITS}&period={STEP_S}",
        uri_escape(&issuer),
        uri_escape(call),
        base32(secret),
        uri_escape(&issuer)
    )
}

/// The QR code of `text` as a square of dark (true) and light modules, with no border.
pub fn qr_modules(text: &str) -> Result<(usize, Vec<bool>), String> {
    let code = qrcode::QrCode::with_error_correction_level(text.as_bytes(), qrcode::EcLevel::M).map_err(|e| e.to_string())?;
    let w = code.width();
    let dark = code.to_colors().into_iter().map(|c| c == qrcode::Color::Dark).collect();
    Ok((w, dark))
}

/// The QR code as an SVG drawing (for the screen).
pub fn qr_svg(text: &str) -> Result<String, String> {
    let (w, dark) = qr_modules(text)?;
    let q = 4;
    let size = w + 2 * q;
    let mut path = String::new();
    for y in 0..w {
        for x in 0..w {
            if dark[y * w + x] {
                path.push_str(&format!("M{} {}h1v1h-1z", x + q, y + q));
            }
        }
    }
    Ok(format!(
        "<svg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 {size} {size}' shape-rendering='crispEdges'><rect width='{size}' height='{size}' fill='#fff'/><path d='{path}' fill='#000'/></svg>"
    ))
}

/// The QR code as a PNG picture (for attaching to an email): black on white, 8 pixels
/// a module, with a 4-module white border. Written by hand (stored zlib blocks), so
/// no image library is needed.
pub fn qr_png(text: &str) -> Result<Vec<u8>, String> {
    let (w, dark) = qr_modules(text)?;
    let (scale, q) = (8usize, 4usize);
    let px = (w + 2 * q) * scale;
    let row_bytes = px.div_ceil(8);
    let mut raw = Vec::with_capacity((row_bytes + 1) * px);
    for y in 0..px {
        raw.push(0); // filter: none
        let my = (y / scale) as isize - q as isize;
        let mut row = vec![0xFFu8; row_bytes];
        for x in 0..px {
            let mx = (x / scale) as isize - q as isize;
            let on = mx >= 0 && my >= 0 && (mx as usize) < w && (my as usize) < w && dark[my as usize * w + mx as usize];
            if on {
                row[x / 8] &= !(0x80 >> (x % 8));
            }
        }
        raw.extend(row);
    }
    let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
    let mut ihdr = vec![];
    ihdr.extend((px as u32).to_be_bytes());
    ihdr.extend((px as u32).to_be_bytes());
    ihdr.extend([1, 0, 0, 0, 0]); // 1-bit greyscale
    chunk(&mut png, b"IHDR", &ihdr);
    chunk(&mut png, b"IDAT", &zlib_stored(&raw));
    chunk(&mut png, b"IEND", &[]);
    Ok(png)
}

fn chunk(out: &mut Vec<u8>, ty: &[u8; 4], data: &[u8]) {
    out.extend((data.len() as u32).to_be_bytes());
    let mut c = ty.to_vec();
    c.extend(data);
    out.extend(&c);
    out.extend(crc32(&c).to_be_bytes());
}

fn zlib_stored(data: &[u8]) -> Vec<u8> {
    let mut out = vec![0x78, 0x01];
    let chunks: Vec<&[u8]> = data.chunks(65_535).collect();
    for (i, c) in chunks.iter().enumerate() {
        out.push((i + 1 == chunks.len()) as u8);
        out.extend((c.len() as u16).to_le_bytes());
        out.extend((!(c.len() as u16)).to_le_bytes());
        out.extend(*c);
    }
    let (mut a, mut b) = (1u32, 0u32);
    for &x in data {
        a = (a + x as u32) % 65_521;
        b = (b + a) % 65_521;
    }
    out.extend(((b << 16) | a).to_be_bytes());
    out
}

fn crc32(data: &[u8]) -> u32 {
    let mut c = 0xFFFF_FFFFu32;
    for &b in data {
        c ^= b as u32;
        for _ in 0..8 {
            c = if c & 1 != 0 { 0xEDB8_8320 ^ (c >> 1) } else { c >> 1 };
        }
    }
    !c
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rfc6238_vectors() {
        // RFC 6238 appendix B, SHA-1, last 6 of the 8 digits.
        let s = b"12345678901234567890";
        assert_eq!(code_at(s, step_of(59)), 287_082);
        assert_eq!(code_at(s, step_of(1_111_111_109)), 81_804);
        assert_eq!(code_at(s, step_of(1_234_567_890)), 5_924);
        assert_eq!(code_at(s, step_of(2_000_000_000)), 279_037);
    }

    #[test]
    fn verify_window_and_replay() {
        let s = b"12345678901234567890";
        let now = 1_234_567_890;
        let c = code_at(s, step_of(now));
        let st = verify(s, c, now, 0).unwrap();
        assert!(verify(s, c, now, st).is_none(), "same code twice");
        assert!(verify(s, code_at(s, step_of(now) - 1), now, 0).is_some());
        assert!(verify(s, code_at(s, step_of(now) - 3), now, 0).is_none());
    }

    #[test]
    fn base32_and_uri() {
        assert_eq!(base32(b"12345678901234567890"), "GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ");
        let u = otpauth_uri(b"12345678901234567890", "W9BBS", "K9KSU");
        assert!(u.starts_with("otpauth://totp/RFBOARD%20W9BBS:K9KSU?secret=GEZD"), "{u}");
    }

    #[test]
    fn png_is_png() {
        let p = qr_png("otpauth://totp/x?secret=ABC").unwrap();
        assert_eq!(&p[1..4], b"PNG");
        assert!(qr_svg("hi").unwrap().starts_with("<svg"));
    }
}
