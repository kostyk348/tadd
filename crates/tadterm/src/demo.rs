//! Synthetic demo frame: exercises colors, attributes, Unicode, wide cells,
//! box drawing and the cursor without a running daemon.

use tadd_proto::{encode_color, CellDto, Frame};
use tadd_vt::Color;

use crate::render::*;

pub const DEMO_COLS: u16 = 80;
pub const DEMO_ROWS: u16 = 24;

fn idx(i: u8) -> u32 {
    encode_color(Color::Indexed(i))
}

fn rgb(r: u8, g: u8, b: u8) -> u32 {
    encode_color(Color::Rgb(r, g, b))
}

fn is_wide(c: char) -> bool {
    matches!(c as u32,
        0x1100..=0x115F
        | 0x2E80..=0xA4CF
        | 0xAC00..=0xD7A3
        | 0xF900..=0xFAFF
        | 0xFE30..=0xFE4F
        | 0xFF00..=0xFF60
        | 0xFFE0..=0xFFE6
        | 0x20000..=0x3FFFD)
}

fn put(grid: &mut [CellDto], cols: usize, row: usize, mut col: usize, text: &str, fg: u32, bg: u32, a: u16) -> usize {
    if row >= DEMO_ROWS as usize {
        return col;
    }
    for ch in text.chars() {
        if col >= cols {
            break;
        }
        let wide = is_wide(ch);
        if wide && col + 1 >= cols {
            // No room for the second half: replace with a space.
            grid[row * cols + col] = CellDto { ch: " ".into(), fg, bg, a: a & !WIDE };
            col += 1;
            continue;
        }
        grid[row * cols + col] = CellDto { ch: ch.to_string(), fg, bg, a: a | if wide { WIDE } else { 0 } };
        if wide {
            grid[row * cols + col + 1] =
                CellDto { ch: " ".into(), fg, bg, a: (a & !(WIDE | UNDERLINE | STRIKETHROUGH | HIDDEN)) | WIDE_CONT };
            col += 2;
        } else {
            col += 1;
        }
    }
    col
}

/// Fill a horizontal strip of swatch cells (one cell each) with backgrounds.
fn put_swatches(
    grid: &mut [CellDto],
    cols: usize,
    row: usize,
    mut col: usize,
    colors: &[u32],
    label: &str,
    label_fg: u32,
) -> usize {
    col = put(grid, cols, row, col, label, label_fg, 0, 0);
    for &c in colors {
        if col + 1 >= cols {
            break;
        }
        // Two-cell swatch: a block char on the colored background.
        grid[row * cols + col] = CellDto { ch: "█".into(), fg: c, bg: 0, a: 0 };
        col += 1;
        grid[row * cols + col] = CellDto { ch: " ".into(), fg: 0, bg: c, a: 0 };
        col += 1;
    }
    col
}

/// Build the synthetic demo frame for a theme name ("calm" / "rig").
pub fn demo_frame(theme_name: &str) -> Frame {
    let cols = DEMO_COLS as usize;
    let rows = DEMO_ROWS as usize;
    let mut grid = vec![
        CellDto { ch: " ".into(), fg: 0, bg: 0, a: 0 };
        cols * rows
    ];

    let default_fg = 0u32;
    let dim_fg = idx(8);

    // Header
    put(&mut grid, cols, 0, 0, " tadterm · демо-экран терминала", default_fg, 0, BOLD);
    put(
        &mut grid,
        cols,
        1,
        0,
        &format!(" тема: {} · CPU-рендер (winit + softbuffer + ab_glyph) · 80×24", theme_name),
        dim_fg,
        0,
        DIM,
    );

    // A box made of Unicode line-drawing characters.
    let inner = 60;
    let top = format!(" ┌{}┐", "─".repeat(inner));
    let bottom = format!(" └{}┘", "─".repeat(inner));
    put(&mut grid, cols, 2, 0, &top, default_fg, 0, 0);
    let framed: [(usize, &str, u16, u32); 6] = [
        (3, " обычный текст — default foreground  0123456789 abc ABC", 0, default_fg),
        (4, " жирный BOLD — ярче", BOLD, default_fg),
        (5, " тусклый DIM — приглушённый", DIM, default_fg),
        (6, " инверсный REVERSE — fg и bg меняются местами", REVERSE, default_fg),
        (7, " подчёркнутый UNDERLINE — линия под клеткой", UNDERLINE, default_fg),
        (8, " скрытый HIDDEN — символ не рисуется", HIDDEN, default_fg),
    ];
    for (r, text, a, fg) in framed {
        let line = format!(" │ {:<width$}│", text, width = inner - 2);
        put(&mut grid, cols, r, 0, &line, fg, 0, a);
    }
    put(&mut grid, cols, 9, 0, &bottom, default_fg, 0, 0);

    // ANSI 16 / 256 / truecolor swatches.
    let ansi: Vec<u32> = (0..16u8).map(idx).collect();
    put_swatches(&mut grid, cols, 11, 0, &ansi, " ANSI 0–15:", default_fg);
    let cube: Vec<u32> = [16u8, 21, 196, 201, 51, 226, 46, 196, 232, 244, 255]
        .iter()
        .map(|i| idx(*i))
        .collect();
    put_swatches(&mut grid, cols, 12, 0, &cube, " 256:", default_fg);
    let truecols: Vec<u32> = vec![
        rgb(255, 0, 0),
        rgb(0, 255, 0),
        rgb(0, 0, 255),
        rgb(255, 160, 0),
        rgb(0, 220, 220),
        rgb(200, 80, 255),
        rgb(255, 255, 255),
        rgb(128, 128, 128),
    ];
    put_swatches(&mut grid, cols, 12, 38, &truecols, " RGB:", default_fg);

    // Unicode: Cyrillic, wide characters, symbols.
    put(
        &mut grid,
        cols,
        14,
        0,
        " Кириллица: Привет, мир! Ёжик в тумане — ЁЖ Ёж 0123456789",
        default_fg,
        0,
        0,
    );
    put(
        &mut grid,
        cols,
        15,
        0,
        " Широкие (2 клетки): 宽字符 漢字 テスト 테스트 中文字符",
        default_fg,
        0,
        0,
    );
    put(
        &mut grid,
        cols,
        16,
        0,
        " Символы: «…» — → ✓ ✗ ⏎ █░▒▓ □■•·",
        default_fg,
        0,
        0,
    );

    // A fake shell session.
    put(&mut grid, cols, 18, 0, " user@crag:~/tadd$ ", idx(10), 0, BOLD);
    put(&mut grid, cols, 18, 20, "ls -la", default_fg, 0, 0);
    put(&mut grid, cols, 19, 0, " total 42", default_fg, 0, 0);
    put(&mut grid, cols, 20, 0, " drwxr-xr-x   crates/tadterm", idx(4), 0, 0);
    put(&mut grid, cols, 21, 0, " -rw-r--r--   docs/S0.md", default_fg, 0, 0);
    put(&mut grid, cols, 22, 0, " user@crag:~/tadd$ ", idx(10), 0, BOLD);

    put(
        &mut grid,
        cols,
        23,
        0,
        " [tadterm] q/закрытие окна · Enter · стрелки · Ctrl+C · кириллица",
        dim_fg,
        rgb(0x18, 0x1c, 0x20),
        0,
    );

    Frame {
        pane: 0,
        session: "demo".to_string(),
        cols: DEMO_COLS,
        rows: DEMO_ROWS,
        cursor: [22, 20],
        cursor_visible: true,
        title: "tadterm demo".to_string(),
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
        cells: grid,
    }
}

// ---------------------------------------------------------------- S1 demo world

fn putn(
    grid: &mut [CellDto],
    cols: usize,
    rows: usize,
    row: usize,
    mut col: usize,
    text: &str,
    fg: u32,
    bg: u32,
    a: u16,
) -> usize {
    if row >= rows {
        return col;
    }
    for ch in text.chars() {
        if col >= cols {
            break;
        }
        let wide = is_wide(ch);
        if wide && col + 1 >= cols {
            grid[row * cols + col] = CellDto { ch: " ".into(), fg, bg, a: a & !WIDE };
            col += 1;
            continue;
        }
        grid[row * cols + col] =
            CellDto { ch: ch.to_string(), fg, bg, a: a | if wide { WIDE } else { 0 } };
        if wide {
            grid[row * cols + col + 1] = CellDto {
                ch: " ".into(),
                fg,
                bg,
                a: (a & !(WIDE | UNDERLINE | STRIKETHROUGH | HIDDEN)) | WIDE_CONT,
            };
            col += 2;
        } else {
            col += 1;
        }
    }
    col
}

fn empty_grid(cols: usize, rows: usize) -> Vec<CellDto> {
    vec![CellDto { ch: " ".into(), fg: 0, bg: 0, a: 0 }; cols * rows]
}

fn mk_frame(pane: u32, cols: usize, rows: usize, title: &str, cursor: [u16; 2], cells: Vec<CellDto>) -> Frame {
    Frame {
        pane,
        session: "demo".to_string(),
        cols: cols as u16,
        rows: rows as u16,
        cursor,
        cursor_visible: true,
        title: title.to_string(),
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

fn demo_shell_frame() -> Frame {
    let (cols, rows) = (60usize, 16usize);
    let mut g = empty_grid(cols, rows);
    let prompt = idx(10);
    let cmd = idx(15);
    let cwd = idx(4);
    let dim = idx(8);
    let mut r = 0;
    putn(&mut g, cols, rows, r, 0, " user@crag", prompt, 0, BOLD);
    putn(&mut g, cols, rows, r, 10, ":", dim, 0, 0);
    putn(&mut g, cols, rows, r, 11, "~/tadd", cwd, 0, BOLD);
    putn(&mut g, cols, rows, r, 18, "$ ", prompt, 0, BOLD);
    putn(&mut g, cols, rows, r, 20, "ls -lh", cmd, 0, 0);
    r += 1;
    putn(&mut g, cols, rows, r, 0, " total 48K", dim, 0, 0);
    r += 1;
    for (dir, size) in [("crates", "4.0K"), ("docs", "4.0K"), ("scripts", "4.0K"), ("target", "36K")] {
        let line = format!(" drwxr-xr-x  {size}  {dir}");
        putn(&mut g, cols, rows, r, 0, &line, 0, 0, 0);
        r += 1;
    }
    for file in ["Cargo.toml", "README.md", "LIMITATIONS.md"] {
        let line = format!(" -rw-r--r--   1.2K  {file}");
        putn(&mut g, cols, rows, r, 0, &line, 0, 0, 0);
        r += 1;
    }
    r += 1;
    putn(&mut g, cols, rows, r, 0, " user@crag", prompt, 0, BOLD);
    putn(&mut g, cols, rows, r, 10, ":", dim, 0, 0);
    putn(&mut g, cols, rows, r, 11, "~/tadd", cwd, 0, BOLD);
    putn(&mut g, cols, rows, r, 18, "$ ", prompt, 0, BOLD);
    putn(&mut g, cols, rows, r, 20, "cargo test -p tadterm", cmd, 0, 0);
    r += 1;
    putn(&mut g, cols, rows, r, 0, "   Compiling tadterm v0.1.0", dim, 0, 0);
    r += 1;
    putn(&mut g, cols, rows, r, 0, "    Finished `test` profile in 0.53s", idx(2), 0, 0);
    r += 1;
    putn(&mut g, cols, rows, r, 0, "     Running tests/shot_mock.rs", dim, 0, 0);
    r += 1;
    putn(&mut g, cols, rows, r, 0, "test result: ", 0, 0, 0);
    putn(&mut g, cols, rows, r, 13, "ok", idx(2), 0, BOLD);
    putn(&mut g, cols, rows, r, 16, ". 9 passed; 0 failed", idx(2), 0, 0);
    r += 1;
    putn(&mut g, cols, rows, r, 0, " user@crag", prompt, 0, BOLD);
    putn(&mut g, cols, rows, r, 10, ":", dim, 0, 0);
    putn(&mut g, cols, rows, r, 11, "~/tadd", cwd, 0, BOLD);
    putn(&mut g, cols, rows, r, 18, "$ ", prompt, 0, BOLD);
    let cursor_row = r as u16;
    mk_frame(0, cols, rows, "shell · fish", [cursor_row, 20], g)
}

fn demo_htop_frame() -> Frame {
    let (cols, rows) = (58usize, 16usize);
    let mut g = empty_grid(cols, rows);
    let head = idx(2);
    let bar_on = idx(2);
    let bar_off = idx(8);
    putn(&mut g, cols, rows, 0, 0, " htop · tadd host", head, idx(8), BOLD);
    let bars = [("CPU0", 0.72f32), ("CPU1", 0.41), ("CPU2", 0.88), ("CPU3", 0.23)];
    for (i, (name, v)) in bars.iter().enumerate() {
        let r = 1 + i;
        putn(&mut g, cols, rows, r, 1, name, 0, 0, 0);
        let n = ((cols - 14) as f32 * v).round() as usize;
        let on = format!("[{}", "█".repeat(n));
        putn(&mut g, cols, rows, r, 6, &on, bar_on, 0, 0);
        let off = format!("{}]", "░".repeat((cols - 14).saturating_sub(n)));
        putn(&mut g, cols, rows, r, 7 + n, &off, bar_off, 0, 0);
        putn(&mut g, cols, rows, r, cols - 6, &format!("{:>3.0}%", v * 100.0), 0, 0, 0);
    }
    putn(&mut g, cols, rows, 5, 0, &format!(" Mem[{}]", "▒".repeat(cols - 10)), idx(4), 0, 0);
    putn(&mut g, cols, rows, 6, 1, "  PID USER      CPU%  MEM%  Command", head, idx(8), BOLD);
    let procs = [
        ("1421", "lain", "37.2", " 4.1", "tadd"),
        ("1899", "lain", "11.4", " 2.0", "tadterm"),
        ("2310", "lain", " 5.1", " 1.2", "fish"),
        ("2412", "lain", " 0.4", " 0.8", "vim src/main.rs"),
        ("2450", "lain", " 2.0", " 0.3", "tail -f /var/log/syslog"),
        ("2499", "lain", " 0.0", " 0.1", "htop"),
    ];
    for (i, (pid, user, cpu, mem, cmd)) in procs.iter().enumerate() {
        let r = 7 + i;
        if r >= rows {
            break;
        }
        let line = format!(" {pid:>5} {user:<8} {cpu:>6} {mem:>5}  {cmd}");
        putn(&mut g, cols, rows, r, 0, &line, if i == 0 { idx(3) } else { 0 }, 0, 0);
    }
    let last = rows - 2;
    putn(&mut g, cols, rows, last, 0, " F1Help  F2Setup F3Search F4Filter F5Tree", idx(8), idx(0), 0);
    mk_frame(1, cols, rows, "htop", [last as u16, 2], g)
}

fn demo_vim_frame() -> Frame {
    let (cols, rows) = (72usize, 18usize);
    let mut g = empty_grid(cols, rows);
    let ln = idx(8);
    let kw = idx(5);
    let ty = idx(3);
    let st = idx(2);
    let cm = idx(8);
    let lines: &[(&str, u32)] = &[
        ("use tadd_proto::{Camera, World};", 0),
        ("", 0),
        ("/// Infinite canvas model for the viewport.", cm),
        ("pub fn fit_all(panes: &[PaneInfo], w: u32, h: u32) -> Camera {", 0),
        ("    let zoom = fit_zoom(panes, w, h);", 0),
        ("    Camera { x, y, zoom }", 0),
        ("}", 0),
        ("", 0),
        ("fn main() {", 0),
        ("    let world = demo_world();", 0),
        ("    render_canvas(&world);", 0),
        ("}", 0),
    ];
    for (i, (text, color)) in lines.iter().enumerate() {
        let r = i;
        let num = format!("{:>3} ", i + 1);
        putn(&mut g, cols, rows, r, 0, &num, ln, 0, 0);
        let fg = if *color != 0 {
            *color
        } else if text.starts_with("pub fn") || text.starts_with("fn ") {
            kw
        } else if text.contains("Camera") || text.contains("World") || text.contains("PaneInfo") {
            ty
        } else if text.contains("render_canvas(&world)") {
            st
        } else {
            0
        };
        putn(&mut g, cols, rows, r, 4, text, fg, 0, 0);
    }
    // Tilde rows.
    for r in (lines.len() + 1)..(rows - 1) {
        putn(&mut g, cols, rows, r, 0, "~", idx(4), 0, 0);
    }
    let status_row = rows - 1;
    putn(
        &mut g,
        cols,
        rows,
        status_row,
        0,
        " NORMAL  src/main.rs                        18,1  All",
        idx(15),
        idx(4),
        BOLD,
    );
    putn(&mut g, cols, rows, status_row, 0, &" ".repeat(cols), 0, idx(4), 0);
    putn(
        &mut g,
        cols,
        rows,
        status_row,
        0,
        " NORMAL  src/main.rs                        18,1  All",
        idx(15),
        idx(4),
        BOLD,
    );
    mk_frame(2, cols, rows, "vim src/main.rs", [12, 8], g)
}

fn demo_log_frame() -> Frame {
    let (cols, rows) = (46usize, 14usize);
    let mut g = empty_grid(cols, rows);
    let ts = idx(8);
    let info = idx(6);
    let warn = idx(3);
    let err = idx(1);
    let ok = idx(2);
    let entries: &[(&str, &str, u32)] = &[
        ("20:00:01", "INFO  daemon listening on unix socket", info),
        ("20:00:02", "INFO  restored world: 4 panes", info),
        ("20:00:03", "INFO  pane 0 spawn /bin/fish", 0),
        ("20:00:03", "INFO  pane 1 spawn htop", 0),
        ("20:00:04", "WARN  pane 3 bell (BEL)", warn),
        ("20:00:05", "INFO  layout event -> 2 clients", info),
        ("20:00:06", "INFO  stats 2Hz cpu=32% mem=6.1G", info),
        ("20:00:08", "ERROR pane 2 osc title parse", err),
        ("20:00:09", "OK    frame seq=118 pane=1", ok),
        ("20:00:10", "INFO  camera.set 12.5,3.0 zoom 0.8", info),
        ("20:00:11", "INFO  bookmark 'home' saved", info),
        ("20:00:12", "INFO  world.json persisted", info),
    ];
    for (i, (time, msg, color)) in entries.iter().enumerate() {
        let r = i;
        if r >= rows {
            break;
        }
        putn(&mut g, cols, rows, r, 0, time, ts, 0, 0);
        putn(&mut g, cols, rows, r, 9, msg, *color, 0, 0);
    }
    mk_frame(3, cols, rows, "logs · tail -f", [rows as u16 - 1, 0], g)
}

/// Synthetic S1 demo world: four panes on the canvas.
pub fn demo_world() -> tadd_proto::World {
    use tadd_proto::{Bookmark, Camera, PaneInfo, World};
    let pane = |id, x, y, cols, rows, title: &str, shell: &str, cpu: f32, attention: bool| PaneInfo {
        id,
        x,
        y,
        cols,
        rows,
        title: title.to_string(),
        shell: shell.to_string(),
        cwd: None,
        argv: None,
        alive: true,
        exit_code: None,
        attention,
        cpu_pct: cpu,
    };
    World {
        session: "demo".to_string(),
        panes: vec![
            pane(0, 0, 0, 60, 16, "shell · fish", "/bin/fish", 1.5, false),
            pane(1, 62, 0, 58, 16, "htop", "htop", 37.2, false),
            pane(2, 0, 18, 72, 18, "vim src/main.rs", "vim", 0.4, false),
            pane(3, 74, 18, 46, 14, "logs · tail -f", "tail", 2.0, true),
        ],
        camera: Camera::default(),
        focus: Some(1),
        bookmarks: vec![Bookmark { name: "home".into(), x: 0.0, y: 0.0, zoom: 1.0 }],
        broadcast: vec![],
    }
}

/// Frames for every pane of [`demo_world`].
pub fn demo_frames() -> std::collections::HashMap<u32, tadd_proto::Frame> {
    let mut m = std::collections::HashMap::new();
    m.insert(0, demo_shell_frame());
    m.insert(1, demo_htop_frame());
    m.insert(2, demo_vim_frame());
    m.insert(3, demo_log_frame());
    m
}

/// Synthetic vitals for the demo HUD.
pub fn demo_stats() -> tadd_proto::Stats {
    tadd_proto::Stats {
        session: "demo".into(),
        panes: vec![
            tadd_proto::PaneStat { pane: 0, cpu_pct: 1.5 },
            tadd_proto::PaneStat { pane: 1, cpu_pct: 37.2 },
            tadd_proto::PaneStat { pane: 2, cpu_pct: 0.4 },
            tadd_proto::PaneStat { pane: 3, cpu_pct: 2.0 },
        ],
        cpu_pct: 32.5,
        mem_used_mb: 6144,
        mem_total_mb: 16384,
    }
}

/// A smaller demo frame used by tests (10x4, "HELLO" + colors).
pub fn mini_frame() -> Frame {
    let cols = 10usize;
    let rows = 4usize;
    let mut grid = vec![CellDto { ch: " ".into(), fg: 0, bg: 0, a: 0 }; cols * rows];
    let text = "HELLO";
    for (i, ch) in text.chars().enumerate() {
        grid[cols + i] = CellDto {
            ch: ch.to_string(),
            fg: idx((i % 6 + 1) as u8),
            bg: 0,
            a: 0,
        };
    }
    grid[2 * cols].fg = 0;
    grid[2 * cols].bg = idx(4);
    grid[2 * cols].a = REVERSE;
    grid[2 * cols].ch = "R".into();
    grid[3 * cols + 9].a = UNDERLINE;
    Frame {
        pane: 0,
        session: "mini".to_string(),
        cols: cols as u16,
        rows: rows as u16,
        cursor: [1, 6],
        cursor_visible: true,
        title: "mini".into(),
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
        cells: grid,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn demo_frame_is_well_formed() {
        let f = demo_frame("calm");
        assert_eq!(f.cols, DEMO_COLS);
        assert_eq!(f.rows, DEMO_ROWS);
        assert_eq!(f.cells.len() as u16, DEMO_COLS * DEMO_ROWS);
        assert!(f.cursor_visible);
        assert!(f.text().contains("Привет"));
        assert!(f.text().contains("宽字符"));
        // Wide chars occupy two cells, the continuation is marked WIDE_CONT.
        let wide_pos = f
            .cells
            .iter()
            .position(|c| c.a & WIDE != 0)
            .expect("a WIDE cell");
        assert!(f.cells[wide_pos + 1].a & WIDE_CONT != 0);
        // Attributes present.
        for a in [BOLD, DIM, REVERSE, UNDERLINE, HIDDEN, WIDE, WIDE_CONT] {
            assert!(f.cells.iter().any(|c| c.a & a != 0), "missing attr {a}");
        }
    }

    #[test]
    fn mini_frame_text() {
        let f = mini_frame();
        assert_eq!(f.cols, 10);
        assert_eq!(f.text().lines().next().unwrap(), "");
        assert_eq!(f.text().lines().nth(1).unwrap(), "HELLO");
    }
}
