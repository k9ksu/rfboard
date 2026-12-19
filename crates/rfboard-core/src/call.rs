//! Callsigns.

/// A plausible amateur callsign: 3-12 characters of A-Z, 0-9 and `/`, with at least
/// one letter and one digit (same rule as RFCHAT's protocol::is_call). An SSID such as
/// `-1` is allowed at the end.
pub fn is_call(s: &str) -> bool {
    let base = match s.rsplit_once('-') {
        Some((b, ssid)) if !ssid.is_empty() && ssid.len() <= 2 && ssid.chars().all(|c| c.is_ascii_digit()) => b,
        _ => s,
    };
    if base.len() < 3 || base.len() > 10 {
        return false;
    }
    let parts: Vec<&str> = base.split('/').collect();
    if parts.len() > 3 || parts.iter().any(|p| p.is_empty() || p.len() > 7) {
        return false;
    }
    let ok = base.chars().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '/');
    ok && base.chars().any(|c| c.is_ascii_digit()) && base.chars().any(|c| c.is_ascii_uppercase()) && parts.iter().any(|p| p.len() >= 3)
}

/// Upper-cased and trimmed.
pub fn norm(s: &str) -> String {
    s.trim().to_ascii_uppercase()
}

#[cfg(test)]
mod tests {
    #[test]
    fn calls() {
        assert!(super::is_call("K9KSU"));
        assert!(super::is_call("K9KSU-1"));
        assert!(super::is_call("VE3/W1AW"));
        assert!(!super::is_call("HELLO"));
        assert!(!super::is_call("k9ksu"));
    }
}
