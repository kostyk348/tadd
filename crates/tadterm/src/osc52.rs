//! S8: OSC 52 clipboard support (opt-in via `TADD_OSC52=1`).
//!
//! Contains a tiny standard-base64 decoder (no new crate dependencies) and
//! per-pane sequence tracking so a repeated frame never re-applies the same
//! clipboard payload. The client only acts when the environment variable is
//! exactly `"1"`; everything else is a silent no-op.

use std::collections::HashMap;

/// `true` only when `TADD_OSC52` is exactly `"1"`.
pub fn enabled_from_env(v: Option<&str>) -> bool {
    v == Some("1")
}

/// Read `TADD_OSC52` from the process environment (unset/other -> off).
pub fn enabled_from_env_var() -> bool {
    match std::env::var("TADD_OSC52") {
        Ok(v) => enabled_from_env(Some(&v)),
        Err(_) => false,
    }
}

/// Decode standard base64 (RFC 4648 alphabet, `=` padding optional).
///
/// Empty input decodes to empty bytes (OSC 52 clear). Rejects invalid
/// characters, `=` inside data, wrong padding counts and a length that is
/// `4k+1`; never panics.
pub fn decode_base64(s: &str) -> Result<Vec<u8>, String> {
    if s.is_empty() {
        return Ok(Vec::new());
    }
    let bytes = s.as_bytes();
    let mut pad = 0usize;
    let mut end = bytes.len();
    while end > 0 && bytes[end - 1] == b'=' {
        pad += 1;
        end -= 1;
        if pad > 2 {
            return Err("invalid base64: too much padding".into());
        }
    }
    if pad > 0 && bytes.len() % 4 != 0 {
        return Err("invalid base64: padded length not a multiple of 4".into());
    }
    let data = &bytes[..end];
    if data.contains(&b'=') {
        return Err("invalid base64: '=' inside data".into());
    }
    if data.len() % 4 == 1 {
        return Err("invalid base64: bad length".into());
    }
    if pad > 0 {
        let expected = match data.len() % 4 {
            3 => 1,
            2 => 2,
            _ => return Err("invalid base64: bad padding".into()),
        };
        if pad != expected {
            return Err("invalid base64: padding mismatch".into());
        }
    }
    let mut out = Vec::with_capacity(data.len() * 3 / 4);
    let mut acc: u32 = 0;
    let mut bits: u32 = 0;
    for &b in data {
        let v: u32 = match b {
            b'A'..=b'Z' => (b - b'A') as u32,
            b'a'..=b'z' => (b - b'a' + 26) as u32,
            b'0'..=b'9' => (b - b'0' + 52) as u32,
            b'+' => 62,
            b'/' => 63,
            _ => return Err(format!("invalid base64 character: {:?}", b as char)),
        };
        acc = (acc << 6) | v;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= if bits == 0 { 0 } else { (1 << bits) - 1 };
        }
    }
    Ok(out)
}

/// Per-pane applied-OSC52 sequence tracker.
#[derive(Debug, Default, Clone)]
pub struct Osc52State {
    enabled: bool,
    seen: HashMap<u32, u64>,
}

impl Osc52State {
    pub fn new(enabled: bool) -> Self {
        Osc52State { enabled, seen: HashMap::new() }
    }

    pub fn from_env() -> Self {
        Self::new(enabled_from_env_var())
    }

    pub fn enabled(&self) -> bool {
        self.enabled
    }

    /// Should this frame's OSC 52 payload be applied? Returns `true` once per
    /// new `(pane, seq)` while enabled; a repeated/lower seq for the same pane
    /// returns `false`. Disabled state consumes nothing and returns `false`.
    pub fn accept(&mut self, pane: u32, seq: u64) -> bool {
        if !self.enabled {
            return false;
        }
        if self.seen.get(&pane) == Some(&seq) {
            return false;
        }
        self.seen.insert(pane, seq);
        true
    }

    /// Last applied sequence for a pane (tests/diagnostics).
    pub fn last_seq(&self, pane: u32) -> Option<u64> {
        self.seen.get(&pane).copied()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_decodes_valid_and_padded_payloads() {
        assert_eq!(decode_base64("").unwrap(), b"");
        assert_eq!(decode_base64("T1NDNTI=").unwrap(), b"OSC52");
        assert_eq!(decode_base64("T1NDNTI").unwrap(), b"OSC52"); // unpadded
        assert_eq!(decode_base64("SGVsbG8=").unwrap(), b"Hello");
        assert_eq!(decode_base64("SGVsbG8").unwrap(), b"Hello");
        assert_eq!(decode_base64("SGVsbG8h").unwrap(), b"Hello!");
        assert_eq!(decode_base64("QQ==").unwrap(), b"A");
        assert_eq!(decode_base64("QUI=").unwrap(), b"AB");
        assert_eq!(decode_base64("QUJD").unwrap(), b"ABC");
        assert_eq!(decode_base64("AP8=").unwrap(), vec![0x00, 0xff]);
    }

    #[test]
    fn base64_rejects_invalid_input_without_panicking() {
        for bad in [
            "!!!!",
            "SGVs=bG8=",
            "SGVsbG8===",
            "SGVsbG8==",
            "A",
            "QUJD=",
            "QUJD==",
            "===",
            "SGV sbG8=",
            "T1ND\nNTI=",
        ] {
            let err = decode_base64(bad).unwrap_err();
            assert!(err.contains("base64"), "{bad:?} -> {err}");
        }
        // Bad padding counts on valid chars.
        assert!(decode_base64("QQ=").is_err());
        assert!(decode_base64("QQ===").is_err());
        assert!(decode_base64("QUI==").is_err());
    }

    #[test]
    fn seq_dedupe_applies_once_per_pane_and_seq() {
        let mut st = Osc52State::new(true);
        assert!(st.accept(0, 1));
        assert!(!st.accept(0, 1), "same seq must not re-apply");
        assert!(!st.accept(0, 1));
        assert!(st.accept(0, 2), "new seq applies");
        assert!(st.accept(1, 1), "tracked per pane id");
        assert!(!st.accept(1, 1));
        assert_eq!(st.last_seq(0), Some(2));
        assert_eq!(st.last_seq(1), Some(1));
        assert_eq!(st.last_seq(9), None);
        // A stale (older) seq is still "changed" from the last applied one.
        assert!(st.accept(0, 1));
        assert_eq!(st.last_seq(0), Some(1));
    }

    #[test]
    fn env_off_does_nothing() {
        assert!(!enabled_from_env(None));
        assert!(!enabled_from_env(Some("")));
        assert!(!enabled_from_env(Some("0")));
        assert!(!enabled_from_env(Some("true")));
        assert!(!enabled_from_env(Some("11")));
        assert!(!enabled_from_env(Some(" 1")));
        assert!(enabled_from_env(Some("1")));

        let mut st = Osc52State::new(false);
        assert!(!st.enabled());
        assert!(!st.accept(0, 1));
        assert!(!st.accept(0, 2));
        assert_eq!(st.last_seq(0), None, "disabled state must not record seqs");
    }
}
