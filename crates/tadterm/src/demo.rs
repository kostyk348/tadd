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
        session: "demo".to_string(),
        cols: DEMO_COLS,
        rows: DEMO_ROWS,
        cursor: [22, 20],
        cursor_visible: true,
        title: "tadterm demo".to_string(),
        alt: false,
        app_cursor_keys: false,
        bracketed_paste: false,
        seq: 1,
        scrollback_len: 0,
        cells: grid,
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
        session: "mini".to_string(),
        cols: cols as u16,
        rows: rows as u16,
        cursor: [1, 6],
        cursor_visible: true,
        title: "mini".into(),
        alt: false,
        app_cursor_keys: false,
        bracketed_paste: false,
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
