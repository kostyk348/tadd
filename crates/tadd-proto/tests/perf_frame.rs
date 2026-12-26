//! Daemon-side frame performance probe: `Frame::from_screen_pane` on a
//! 200x60 screen (time per frame) and the JSON size of that frame.
//!
//! Run with `cargo test -p tadd-proto --test perf_frame -- --nocapture`.
//! Numbers are recorded in docs/PERF-TADD.md.

use std::time::Instant;
use tadd_proto::Frame;
use tadd_vt::Screen;

fn build_screen() -> Screen {
    let mut s = Screen::new(200, 60);
    // 60 rows of mixed-attributed text, with some wide chars and colours.
    for r in 0..60 {
        let line = format!(
            "\x1b[{};{}m{:02} \x1b[4:{}munderlined\x1b[0m some text with words and numbers {} \x1b[38;5;{}mcolor\x1b[0m 中文 x",
            r % 2,
            if r % 3 == 0 { 31 } else { 32 },
            r,
            (r % 5) + 1,
            r * 17,
            (r * 7) % 256,
        );
        s.feed(line.as_bytes());
        s.feed(b"\r\n");
    }
    s
}

#[test]
fn frame_build_and_json_size_200x60() {
    let mut s = build_screen();
    assert_eq!((s.cols(), s.rows()), (200, 60));

    // Warm up.
    let warm = Frame::from_screen_pane("perf", 0, &s, 0);
    let _ = serde_json::to_string(&warm).unwrap();

    let iters = 100u32;
    let t0 = Instant::now();
    let mut last = warm;
    for i in 0..iters {
        last = Frame::from_screen_pane("perf", 0, &s, i as u64);
    }
    let build_ns = t0.elapsed().as_nanos() as u64;
    let per_frame_us = build_ns as f64 / iters as f64 / 1000.0;

    let t1 = Instant::now();
    let mut bytes = 0usize;
    for _ in 0..iters {
        let j = serde_json::to_string(&last).unwrap();
        bytes += j.len();
    }
    let ser_ns = t1.elapsed().as_nanos() as u64;
    let per_ser_us = ser_ns as f64 / iters as f64 / 1000.0;
    let serialized_bytes = bytes / iters as usize;
    let json_bytes = serde_json::to_string(&last).unwrap().len();
    assert!(
        serialized_bytes.abs_diff(json_bytes) <= 8,
        "serialized size drift: avg {serialized_bytes} vs {json_bytes}"
    );

    let cell_count = s.cells().len();
    let per_cell_ns = build_ns as f64 / (iters as f64 * cell_count as f64);
    println!(
        "PERF_FRAME 200x60 cells={cell_count} build_us={per_frame_us:.1} per_cell_ns={per_cell_ns:.1} json_us={per_ser_us:.1} json_bytes={json_bytes} bytes_per_cell={:.1}",
        json_bytes as f64 / cell_count as f64
    );

    // Sanity ceilings (far above the measured values; catches pathologies).
    assert!(per_frame_us < 100_000.0, "frame build took {per_frame_us} us");
    assert!(json_bytes < 8 * 1024 * 1024, "frame JSON {json_bytes} bytes");

    // Touch the screen mutably so the loop can't be optimised away.
    s.feed(b"x");
    let _ = Frame::from_screen_pane("perf", 0, &s, 0);
}
