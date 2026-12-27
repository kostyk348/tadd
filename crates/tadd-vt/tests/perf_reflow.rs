//! S6 perf probes for reflow + memory estimate (for docs/PERF-TADD.md and
//! scripts/budget_s6.sh).
//!
//! Run: `cargo test --release -p tadd-vt --test perf_reflow -- --nocapture`
//! (also works in debug; prints `PERF_S6 ...`).

use std::time::Instant;

use tadd_vt::{Cell, Screen, SCROLLBACK_CAP};

fn build_scrollback_screen() -> Screen {
    // 500 lines of wrapped text in the scrollback + a full 60-row screen.
    let mut s = Screen::new(200, 60);
    for i in 0..700usize {
        let line = format!(
            "line {i:04}: the quick brown fox jumps over the lazy dog 0123456789 abcdefghijklmnopqrstuvwxyz 中文 {} {}",
            i * 7 % 1000,
            i * 13 % 997
        );
        s.feed(line.as_bytes());
        s.feed(b"\r\n");
    }
    s
}

fn median_ms(mut v: Vec<f64>) -> f64 {
    v.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let n = v.len();
    if n == 0 {
        return 0.0;
    }
    if n % 2 == 1 {
        v[n / 2]
    } else {
        (v[n / 2 - 1] + v[n / 2]) / 2.0
    }
}

#[test]
fn perf_reflow_500_lines_and_memory() {
    let mut s = build_scrollback_screen();
    assert!(s.scrollback_len() >= 500, "scrollback={}", s.scrollback_len());
    assert!(s.scrollback_len() <= SCROLLBACK_CAP);

    // Warm up one resize pair.
    s.resize(120, 80);
    s.resize(200, 60);

    let n = 9;
    let mut narrow = Vec::with_capacity(n);
    let mut wide = Vec::with_capacity(n);
    for _ in 0..n {
        let t0 = Instant::now();
        s.resize(120, 80);
        narrow.push(t0.elapsed().as_secs_f64() * 1000.0);
        let t1 = Instant::now();
        s.resize(200, 60);
        wide.push(t1.elapsed().as_secs_f64() * 1000.0);
    }
    let ms_narrow = median_ms(narrow);
    let ms_wide = median_ms(wide);
    let sb_lines = s.scrollback_len();

    // Memory estimate: Cell + link id (4 B) + 1 flag bit per visible cell,
    // scrollback stores Cell per cell + 1 flag byte per line (no link ids).
    let cell_size = std::mem::size_of::<Cell>();
    let visible_cells = 200 * 60;
    let screen_bytes =
        visible_cells * cell_size + visible_cells * 4 + 60 + visible_cells; // + line_cont
    let scrollback_bytes = sb_lines * (200 * cell_size + 1);
    let total_bytes = screen_bytes + scrollback_bytes;

    println!(
        "PERF_S6 reflow_narrow_200x60_to_120x80_ms={:.3} reflow_wide_120x80_to_200x60_ms={:.3} lines={} cell_size={} screen_bytes={} scrollback_bytes={} total_bytes={}",
        ms_narrow, ms_wide, sb_lines, cell_size, screen_bytes, scrollback_bytes, total_bytes
    );

    // Sanity: generous ceiling (release is far below; catches pathologies).
    assert!(ms_narrow < 500.0, "reflow too slow: {ms_narrow} ms");
    assert!(ms_wide < 500.0, "reflow too slow: {ms_wide} ms");
    s.feed(b"x");
    assert_eq!(s.cells().len(), 200 * 60);
}
