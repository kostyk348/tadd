//! S6 deterministic fuzz corpus for `tadd-vt::Screen`.
//!
//! No `rand` crate: xorshift64 with fixed seeds. Two generators:
//!  (a) 200 000 random bytes biased towards escape-sequence / UTF-8 bytes,
//!      fed in random chunks of 1..17 bytes with random resizes mid-way;
//!  (b) random *valid* CSI / OSC / ESC / UTF-8 sequences.
//! Invariants checked after every feed: no panic, cells().len() == cols*rows,
//! cursor in bounds, hyperlink_at()/hyperlink_spans()/text() safe,
//! scrollback_len() <= SCROLLBACK_CAP, continuation flag vectors match sizes,
//! resize to random sizes never panics.
//!
//! The seed is printed if the run panics. Must finish in <= 5 s in debug.
//! Run: `cargo test -p tadd-vt fuzz_s6 -- --nocapture`.

use std::panic::{catch_unwind, AssertUnwindSafe};
use std::time::Instant;

use tadd_vt::Screen;

const SEED_A: u64 = 0x5EED_0006_A11CE_001;
const SEED_B: u64 = 0x5EED_0006_B0B0_002;
const SEED_TINY: u64 = 0x5EED_0006_7139_003;

struct Rng {
    state: u64,
}

impl Rng {
    fn new(seed: u64) -> Self {
        Rng { state: seed | 1 }
    }
    fn next_u64(&mut self) -> u64 {
        // xorshift64
        let mut x = self.state;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.state = x;
        x
    }
    fn below(&mut self, n: u64) -> u64 {
        if n == 0 {
            return 0;
        }
        self.next_u64() % n
    }
    fn range(&mut self, lo: usize, hi: usize) -> usize {
        if hi <= lo {
            return lo;
        }
        lo + self.below((hi - lo + 1) as u64) as usize
    }
}

fn check_invariants(s: &Screen, full_text: bool) {
    let cols = s.cols();
    let rows = s.rows();
    assert!(cols >= 1 && rows >= 1, "degenerate size {cols}x{rows}");
    assert_eq!(s.cells().len(), cols * rows, "cells len mismatch");
    let (r, c) = s.cursor();
    assert!(r < rows, "cursor row {r} >= rows {rows}");
    assert!(c < cols, "cursor col {c} >= cols {cols}");
    assert!(
        s.scrollback_len() <= tadd_vt::SCROLLBACK_CAP,
        "scrollback {} > cap",
        s.scrollback_len()
    );
    assert_eq!(
        s.scrollback().len(),
        s.scrollback_continuation().len(),
        "scrollback flag vec out of sync"
    );
    assert_eq!(
        s.line_continuation().len(),
        rows,
        "line continuation vec out of sync"
    );
    for line in s.scrollback() {
        assert!(line.len() <= cols, "scrollback line wider than screen");
    }
    // hyperlink_at must never panic, in range or out of range.
    let _ = s.hyperlink_at(r, c);
    let _ = s.hyperlink_at(rows, cols);
    let _ = s.hyperlink_at(usize::MAX, usize::MAX);
    for sp in s.hyperlink_spans() {
        assert!(sp.row < rows && sp.col < cols, "bad span {sp:?}");
        assert!(sp.col + sp.len <= cols, "span crosses row end {sp:?}");
    }
    if full_text {
        let _ = s.text();
        let _ = s.text_with_scrollback();
        for rr in 0..rows {
            let _ = s.row_text(rr);
        }
    }
}

fn gen_byte(r: &mut Rng) -> u8 {
    match r.below(100) {
        0..=11 => 0x1b,
        12..=19 => b'[',
        20..=25 => b']',
        26..=33 => b';',
        34..=45 => b'0' + r.below(10) as u8,
        46..=51 => 0x80 + r.below(0x40) as u8, // UTF-8 continuation bytes
        52..=57 => 0x20 + r.below(0x5f) as u8, // printable ASCII
        58..=63 => match r.below(8) {
            0 => b'\r',
            1 => b'\n',
            2 => b'\x08',
            3 => b'\t',
            4 => 0x07,
            5 => 0x18,
            6 => 0x1b,
            _ => b'\\',
        },
        64..=69 => 0xc2 + r.below(0x33) as u8, // UTF-8 lead byte
        70..=77 => match r.below(10) {
            0 => b'm',
            1 => b'H',
            2 => b'J',
            3 => b'K',
            4 => b'L',
            5 => b'M',
            6 => b'S',
            7 => b'T',
            8 => b'r',
            _ => b'h',
        },
        _ => r.next_u64() as u8,
    }
}

fn resize_random(s: &mut Screen, r: &mut Rng) {
    let cols = if r.below(10) == 0 { r.range(1, 3) } else { r.range(1, 60) };
    let rows = if r.below(10) == 0 { r.range(1, 3) } else { r.range(1, 20) };
    s.resize(cols, rows);
    check_invariants(s, true);
}

/// (a) 200 000 random biased bytes in random chunks 1..17 with random resizes.
fn run_random_bytes(seed: u64) -> (usize, usize) {
    let mut r = Rng::new(seed);
    let mut s = Screen::new(80, 24);
    let mut fed = 0usize;
    let mut chunks = 0usize;
    let target = 200_000usize;
    let mut buf: Vec<u8> = Vec::with_capacity(17);
    while fed < target {
        let len = r.range(1, 17).min(target - fed);
        buf.clear();
        for _ in 0..len {
            buf.push(gen_byte(&mut r));
        }
        s.feed(&buf);
        fed += len;
        chunks += 1;
        // Cheap invariants every chunk; text/scrollback walk periodically.
        check_invariants(&s, chunks % 257 == 0);
        // Random resizes mid-way (also cover alt enter/exit).
        if chunks % 311 == 0 {
            resize_random(&mut s, &mut r);
        }
        if chunks % 2003 == 0 {
            s.feed(b"\x1b[?1049h");
            check_invariants(&s, true);
            s.feed(b"\x1b[?1049l");
            check_invariants(&s, true);
        }
        let _ = s.take_responses();
        let _ = s.take_bell();
        let _ = s.take_osc133();
    }
    check_invariants(&s, true);
    (fed, chunks)
}

/// (b) Random *valid* CSI / OSC / ESC / UTF-8 sequences (no arbitrary garbage).
fn gen_valid_sequence(r: &mut Rng, out: &mut Vec<u8>) {
    out.clear();
    match r.below(24) {
        0..=3 => {
            // SGR: a few random attributes / colors.
            out.extend_from_slice(b"\x1b[");
            let n = r.range(0, 3);
            for i in 0..n {
                if i > 0 {
                    out.push(b';');
                }
                match r.below(8) {
                    0 => out.extend_from_slice(b"0"),
                    1 => out.extend_from_slice(b"1"),
                    2 => out.extend_from_slice(b"4"),
                    3 => out.extend_from_slice(b"31"),
                    4 => out.extend_from_slice(b"42"),
                    5 => out.extend_from_slice(b"38;5;123"),
                    6 => out.extend_from_slice(b"48;2;10;20;30"),
                    _ => out.extend_from_slice(b"7"),
                }
            }
            out.push(b'm');
        }
        4..=6 => {
            // Cursor positioning / movement / erase.
            let f = [b'H', b'f', b'A', b'B', b'C', b'D', b'G', b'd', b'J', b'K', b'X', b'@', b'P', b'L', b'M', b'S', b'T', b'r', b'b', b'g']
                [r.range(0, 19)];
            out.extend_from_slice(b"\x1b[");
            if r.below(3) != 0 {
                out.extend_from_slice(format!("{}", r.range(0, 99)).as_bytes());
                if r.below(3) == 0 {
                    out.push(b';');
                    out.extend_from_slice(format!("{}", r.range(0, 99)).as_bytes());
                }
            }
            out.push(f);
        }
        7..=8 => {
            // Private modes (autowrap, alt screen, mouse, sync, 1049/47/1047).
            let modes = ["?7", "?25", "?1049", "?1047", "?47", "?1000", "?2004", "?2026", "?6"];
            out.extend_from_slice(b"\x1b[");
            out.extend_from_slice(modes[r.range(0, modes.len() - 1)].as_bytes());
            out.push(if r.below(2) == 0 { b'h' } else { b'l' });
        }
        9..=11 => {
            // OSC 8 hyperlinks (open, close, with/without id).
            out.extend_from_slice(b"\x1b]8;");
            if r.below(2) == 0 {
                out.extend_from_slice(b"id=abc:");
            }
            if r.below(4) == 0 {
                out.extend_from_slice(b"https://example.org/");
            }
            out.extend_from_slice(b";https://example.org/fuzz");
            out.extend_from_slice(if r.below(2) == 0 { b"\x07" } else { b"\x1b\\" });
        }
        12..=13 => {
            // OSC 0/1/2/7/133 titles and shell integration markers.
            let body = [
                "0;title",
                "2;fuzz title",
                "7;file:///tmp/x",
                "133;A",
                "133;B;cmd=ls",
                "133;C",
                "133;D;0",
                "1;icon",
            ][r.range(0, 7)];
            out.extend_from_slice(b"\x1b]");
            out.extend_from_slice(body.as_bytes());
            out.extend_from_slice(if r.below(2) == 0 { b"\x07" } else { b"\x1b\\" });
        }
        14..=15 => {
            // ESC sequences.
            let f = [b'7', b'8', b'D', b'E', b'M', b'H', b'c', b'=', b'>'][r.range(0, 8)];
            out.push(0x1b);
            out.push(f);
        }
        16..=17 => {
            // ASCII text + CR/LF.
            for _ in 0..r.range(1, 9) {
                match r.below(8) {
                    0 => out.push(b'\r'),
                    1 => out.push(b'\n'),
                    _ => out.push(0x20 + r.below(0x5f) as u8),
                }
            }
        }
        18..=21 => {
            // UTF-8 characters: ASCII, 2-byte, CJK (3-byte), emoji (4-byte).
            for _ in 0..r.range(1, 6) {
                match r.below(6) {
                    0 => out.push(b'x'),
                    1 => out.push(0xc3),
                    _ => {
                        let s = ["é", "中", "文", "日", "🧪", "Ω"][r.range(0, 5)];
                        out.extend_from_slice(s.as_bytes());
                    }
                }
            }
        }
        _ => {
            // Combining mark / zero-width and a smattering of control bytes.
            match r.below(4) {
                0 => out.extend_from_slice("\u{0301}".as_bytes()),
                1 => out.extend_from_slice("\u{200b}".as_bytes()),
                2 => out.push(0x1b),
                _ => out.push(0x7f),
            }
        }
    }
}

fn run_valid_sequences(seed: u64) -> usize {
    let mut r = Rng::new(seed);
    let mut s = Screen::new(40, 12);
    let mut seq = Vec::with_capacity(128);
    let iters = 4000usize;
    for i in 0..iters {
        gen_valid_sequence(&mut r, &mut seq);
        // Feed in random 1..17 byte chunks too, to exercise split sequences.
        let mut off = 0;
        while off < seq.len() {
            let n = r.range(1, 17).min(seq.len() - off);
            s.feed(&seq[off..off + n]);
            off += n;
            check_invariants(&s, false);
        }
        check_invariants(&s, i % 64 == 0);
        if i % 97 == 0 {
            resize_random(&mut s, &mut r);
        }
    }
    check_invariants(&s, true);
    iters
}

/// Small screens (1..3 columns/rows) catch wide-char and bounds edge cases fast.
fn run_tiny_screens(seed: u64) -> usize {
    let mut r = Rng::new(seed);
    let sizes = [(1usize, 1usize), (1, 3), (2, 2), (3, 1), (5, 2), (2, 5)];
    let mut fed = 0usize;
    for (cols, rows) in sizes {
        let mut s = Screen::new(cols, rows);
        let mut buf = Vec::with_capacity(17);
        for i in 0..1500 {
            let len = r.range(1, 17);
            buf.clear();
            for _ in 0..len {
                buf.push(gen_byte(&mut r));
            }
            s.feed(&buf);
            fed += len;
            if i % 5 == 0 {
                check_invariants(&s, true);
            } else {
                check_invariants(&s, false);
            }
            if i % 211 == 0 {
                resize_random(&mut s, &mut r);
            }
        }
        check_invariants(&s, true);
    }
    fed
}

#[test]
fn fuzz_s6_random_bytes_200k() {
    let t0 = Instant::now();
    let seed = SEED_A;
    let res = catch_unwind(AssertUnwindSafe(|| run_random_bytes(seed)));
    match res {
        Ok((fed, chunks)) => {
            let dt = t0.elapsed();
            println!(
                "FUZZ_S6 random_bytes seed={seed:#x} bytes={fed} chunks={chunks} elapsed_ms={}",
                dt.as_millis()
            );
            assert!(dt.as_secs_f64() <= 5.0, "fuzz S6 random bytes too slow: {dt:?}");
        }
        Err(e) => {
            eprintln!("FUZZ_S6 FAIL seed={seed:#x} phase=random_bytes");
            std::panic::resume_unwind(e);
        }
    }
}

#[test]
fn fuzz_s6_valid_sequences() {
    let t0 = Instant::now();
    let seed = SEED_B;
    let res = catch_unwind(AssertUnwindSafe(|| run_valid_sequences(seed)));
    match res {
        Ok(iters) => {
            let dt = t0.elapsed();
            println!(
                "FUZZ_S6 valid_sequences seed={seed:#x} iters={iters} elapsed_ms={}",
                dt.as_millis()
            );
            assert!(dt.as_secs_f64() <= 5.0, "fuzz S6 valid sequences too slow: {dt:?}");
        }
        Err(e) => {
            eprintln!("FUZZ_S6 FAIL seed={seed:#x} phase=valid_sequences");
            std::panic::resume_unwind(e);
        }
    }
}

#[test]
fn fuzz_s6_tiny_screens() {
    let t0 = Instant::now();
    let seed = SEED_TINY;
    let res = catch_unwind(AssertUnwindSafe(|| run_tiny_screens(seed)));
    match res {
        Ok(fed) => {
            let dt = t0.elapsed();
            println!(
                "FUZZ_S6 tiny_screens seed={seed:#x} bytes={fed} elapsed_ms={}",
                dt.as_millis()
            );
            assert!(dt.as_secs_f64() <= 5.0, "fuzz S6 tiny screens too slow: {dt:?}");
        }
        Err(e) => {
            eprintln!("FUZZ_S6 FAIL seed={seed:#x} phase=tiny_screens");
            std::panic::resume_unwind(e);
        }
    }
}
