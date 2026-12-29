//! Headless render performance probes used by `scripts/perf_latency.sh`.
//!
//! Prints `PERF ...` lines (median of N runs) for:
//! * `render_frame` — full frame draw of a 200×60 grid;
//! * row-damage draw — redraw after a single cell changed (`RenderTarget`);
//! * `render_canvas` — full 1200×800 canvas with the demo world.
//!
//! These tests are timing probes, not correctness assertions: they only check
//! structural invariants (dimensions, damaged row count) so a slow/loaded host
//! never fails the gate.

use std::time::Instant;

use tadd_proto::{Camera, Frame};
use tadterm::canvas::{render_canvas, CanvasCache, CanvasState};
use tadterm::demo::{demo_frames, demo_stats, demo_world};
use tadterm::font::Font;
use tadterm::render::{render_frame, RenderTarget, RowMark, Theme};

fn big_frame(cols: u16, rows: u16) -> Frame {
    let mut cells = Vec::with_capacity(cols as usize * rows as usize);
    for r in 0..rows as usize {
        for c in 0..cols as usize {
            let ch = char::from_u32(b'!' as u32 + ((r * 7 + c * 3) % 90) as u32).unwrap();
            cells.push(tadd_proto::CellDto {
                ch: ch.to_string(),
                fg: if (r + c) % 5 == 0 { 1 + (c % 7) as u32 * 0 + 2 } else { 0 },
                bg: if r % 11 == 0 { 1 } else { 0 },
                a: if (r + c) % 13 == 0 { 1 << 3 } else { 0 },
            });
        }
    }
    Frame {
        session: "perf".into(),
        pane: 0,
        cols,
        rows,
        cursor: [rows - 1, 0],
        cursor_visible: true,
        title: "perf".into(),
        alt: false,
        app_cursor_keys: false,
        bracketed_paste: false,
        mouse_mode: 0,
        cursor_shape: 0,
        kitty_flags: 0,
        osc52: None,
        osc52_seq: 0,
        links: Vec::new(),
        seq: 1,
        scrollback_len: 0,
        cells,
    }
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

fn font() -> Font {
    Font::load(None, 16.0).expect("need a font for perf tests")
}

#[test]
fn perf_frame_render_median() {
    let f = font();
    let theme = Theme::calm();
    let frame = big_frame(200, 60);
    let n = 9;
    // Warm the glyph cache first (the first frame rasterizes every glyph).
    let _ = render_frame(&frame, &f, f.cell_w, f.cell_h, &theme);
    let mut times = Vec::with_capacity(n);
    for _ in 0..n {
        let t0 = Instant::now();
        let (w, h, px) = render_frame(&frame, &f, f.cell_w, f.cell_h, &theme);
        let dt = t0.elapsed().as_secs_f64() * 1000.0;
        assert_eq!(px.len(), (w * h) as usize);
        times.push(dt);
    }
    let med = median_ms(times.clone());
    let max = times.iter().cloned().fold(0.0f64, f64::max);
    println!(
        "PERF render_full_ms={:.3} render_full_max_ms={:.3} grid=200x60 n={n}",
        med, max
    );
}

#[test]
fn perf_row_damage_render_median() {
    let f = font();
    let theme = Theme::calm();
    let mut frame = big_frame(200, 60);
    let mut target = RenderTarget::new();
    // Full draw establishes the row cache.
    target.draw(&frame, &f, f.cell_w, f.cell_h, &theme, true, None, &[], true);
    let full_rows = target.damaged_rows;
    assert_eq!(full_rows, 60, "initial draw damages every row");
    let n = 9;
    let mut times = Vec::with_capacity(n);
    for i in 0..n {
        // Change one cell in the middle row only.
        let idx = 30 * frame.cols as usize + 10;
        frame.cells[idx].ch = char::from_u32(b'a' as u32 + i as u32).unwrap().to_string();
        frame.seq += 1;
        let t0 = Instant::now();
        target.draw(&frame, &f, f.cell_w, f.cell_h, &theme, true, None, &[], true);
        let dt = t0.elapsed().as_secs_f64() * 1000.0;
        assert_eq!(target.damaged_rows, 1, "only the changed row is redrawn");
        times.push(dt);
    }
    let med = median_ms(times.clone());
    let max = times.iter().cloned().fold(0.0f64, f64::max);
    let _ = RowMark { row: 0, col0: 0, col1: 0, color: 0 };
    println!(
        "PERF render_damage_ms={:.3} render_damage_max_ms={:.3} damaged_rows=1 grid=200x60 n={n}",
        med, max
    );
}

#[test]
fn perf_canvas_render_median() {
    let f = font();
    let theme = Theme::calm();
    let world = demo_world();
    let frames = demo_frames();
    let stats = demo_stats();
    let mut cache = CanvasCache::new(f);
    let cam = Camera { x: -0.5, y: 0.0, zoom: 1.0 };
    let st = CanvasState {
        world: &world,
        frames: &frames,
        stats: Some(&stats),
        camera: cam,
        theme: &theme,
        help: false,
        prefix_pending: false,
        frame_ms: 0.0,
        clock: "12:00".into(),
        preview: None,
        scroll: None,
        search: None,
        blocks: None,
        card: None,
        ai: None,
        status: None,
        live_sel: None,
        hover_link: None,
        ime_preedit: None,
        ime_enabled: false,
    };
    let n = 9;
    // Warm caches (bodies rendered once).
    let _ = render_canvas(&mut cache, &st, 1200, 800);
    let mut times = Vec::with_capacity(n);
    for _ in 0..n {
        let t0 = Instant::now();
        let (w, h, px) = render_canvas(&mut cache, &st, 1200, 800);
        let dt = t0.elapsed().as_secs_f64() * 1000.0;
        assert_eq!((w, h, px.len()), (1200, 800, 1200 * 800));
        times.push(dt);
    }
    let med = median_ms(times.clone());
    let max = times.iter().cloned().fold(0.0f64, f64::max);
    println!(
        "PERF canvas_render_ms={:.3} canvas_render_max_ms={:.3} canvas=1200x800 n={n}",
        med, max
    );
}
