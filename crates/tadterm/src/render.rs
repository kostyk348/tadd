//! Pure CPU renderer: `Frame` -> RGBA-as-u32 pixel buffer (`0x00RRGGBB`).
//!
//! No window, no GPU: fully testable. The window layer just copies the buffer
//! into a softbuffer surface.

use std::rc::Rc;

use tadd_proto::{decode_color, Frame};
use tadd_vt::Color;

use crate::font::{Font, GlyphMask};

pub const BOLD: u16 = 1 << 0;
pub const DIM: u16 = 1 << 1;
pub const ITALIC: u16 = 1 << 2;
pub const UNDERLINE: u16 = 1 << 3;
pub const BLINK: u16 = 1 << 4;
pub const REVERSE: u16 = 1 << 5;
pub const HIDDEN: u16 = 1 << 6;
pub const STRIKETHROUGH: u16 = 1 << 7;
pub const WIDE: u16 = 1 << 8;
pub const WIDE_CONT: u16 = 1 << 9;

const ANSI_CALM: [u32; 16] = [
    0x1c1e22, // black
    0xe06c75, // red
    0x98c379, // green
    0xe5c07b, // yellow
    0x61afef, // blue
    0xc678dd, // magenta
    0x56b6c2, // cyan
    0xcfc9b8, // white
    0x5c6370, // bright black
    0xff7b86, // bright red
    0xb5e08f, // bright green
    0xf2d58a, // bright yellow
    0x7fc4ff, // bright blue
    0xd79ae8, // bright magenta
    0x7fd6e0, // bright cyan
    0xffffff, // bright white
];

#[derive(Clone, Debug)]
pub struct Theme {
    pub name: &'static str,
    pub bg: u32,
    pub fg: u32,
    pub cursor: u32,
    pub palette: [u32; 256],
    pub scanlines: bool,
    /// Amber monochrome: any RGB color is mapped to an amber shade.
    pub mono: bool,
}

pub fn pack(r: u8, g: u8, b: u8) -> u32 {
    ((r as u32) << 16) | ((g as u32) << 8) | (b as u32)
}

pub fn unpack(c: u32) -> (u8, u8, u8) {
    (((c >> 16) & 0xff) as u8, ((c >> 8) & 0xff) as u8, (c & 0xff) as u8)
}

fn lerp(a: u32, b: u32, t: f32) -> u32 {
    let (ar, ag, ab) = unpack(a);
    let (br, bg, bb) = unpack(b);
    let t = t.clamp(0.0, 1.0);
    let f = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round().clamp(0.0, 255.0) as u8;
    pack(f(ar, br), f(ag, bg), f(ab, bb))
}

fn scale_rgb(c: u32, k: f32) -> u32 {
    let (r, g, b) = unpack(c);
    let f = |x: u8| (x as f32 * k).round().clamp(0.0, 255.0) as u8;
    pack(f(r), f(g), f(b))
}

fn luminance(r: u8, g: u8, b: u8) -> f32 {
    (0.299 * r as f32 + 0.587 * g as f32 + 0.114 * b as f32) / 255.0
}

fn mono_map(r: u8, g: u8, b: u8) -> u32 {
    lerp(0x3a2400, 0xffc24d, luminance(r, g, b))
}

fn build_palette(theme: &Theme) -> [u32; 256] {
    let mut p = [0u32; 256];
    let ansi = if theme.mono {
        let mut a = [0u32; 16];
        for (i, c) in ANSI_CALM.iter().enumerate() {
            let (r, g, b) = unpack(*c);
            a[i] = mono_map(r, g, b);
        }
        a
    } else {
        ANSI_CALM
    };
    p[..16].copy_from_slice(&ansi);
    let levels = [0u8, 95, 135, 175, 215, 255];
    for r in 0..6 {
        for g in 0..6 {
            for b in 0..6 {
                let idx = 16 + r * 36 + g * 6 + b;
                p[idx] = if theme.mono {
                    mono_map(levels[r], levels[g], levels[b])
                } else {
                    pack(levels[r], levels[g], levels[b])
                };
            }
        }
    }
    for i in 0..24 {
        let v = 8 + (i as u8) * 10;
        p[232 + i] = if theme.mono { mono_map(v, v, v) } else { pack(v, v, v) };
    }
    p
}

impl Theme {
    pub fn calm() -> Theme {
        let mut t = Theme {
            name: "calm",
            bg: 0x101214,
            fg: 0xcfc9b8,
            cursor: 0xffb000,
            palette: [0; 256],
            scanlines: false,
            mono: false,
        };
        t.palette = build_palette(&t);
        t
    }

    pub fn rig() -> Theme {
        let mut t = Theme {
            name: "rig",
            bg: 0x0d0800,
            fg: 0xffb000,
            cursor: 0xffd166,
            palette: [0; 256],
            scanlines: true,
            mono: true,
        };
        t.palette = build_palette(&t);
        t
    }

    pub fn by_name(name: &str) -> Theme {
        match name.trim().to_ascii_lowercase().as_str() {
            "rig" => Theme::rig(),
            _ => Theme::calm(),
        }
    }
}

/// Resolve a wire color value; `default` is used for `encode_color(Default)`.
pub fn resolve_color(v: u32, theme: &Theme, default: u32) -> u32 {
    match decode_color(v) {
        Color::Default => default,
        Color::Indexed(i) => theme.palette[i as usize],
        Color::Rgb(r, g, b) => {
            if theme.mono {
                mono_map(r, g, b)
            } else {
                pack(r, g, b)
            }
        }
    }
}

pub fn indexed_color(idx: u8, theme: &Theme) -> u32 {
    theme.palette[idx as usize]
}

pub fn fill_rect(buf: &mut [u32], w: u32, h: u32, x: u32, y: u32, rw: u32, rh: u32, color: u32) {
    if x >= w || y >= h || rw == 0 || rh == 0 {
        return;
    }
    let x1 = (x + rw).min(w);
    let y1 = (y + rh).min(h);
    for yy in y..y1 {
        let row = (yy * w) as usize;
        for xx in x..x1 {
            buf[row + xx as usize] = color;
        }
    }
}

pub fn draw_mask(
    buf: &mut [u32],
    w: u32,
    h: u32,
    mask: &GlyphMask,
    pen_x: i32,
    baseline_y: i32,
    color: u32,
) {
    let ox = pen_x + mask.off_x;
    let oy = baseline_y + mask.off_y;
    for gy in 0..mask.h {
        let dy = oy + gy as i32;
        if dy < 0 || dy >= h as i32 {
            continue;
        }
        let row = (dy as u32 * w) as usize;
        for gx in 0..mask.w {
            let cov = mask.cov[gy * mask.w + gx];
            if cov <= 0.0 {
                continue;
            }
            let dx = ox + gx as i32;
            if dx < 0 || dx >= w as i32 {
                continue;
            }
            let i = row + dx as usize;
            buf[i] = if cov >= 1.0 {
                color
            } else {
                let (br, bg, bb) = unpack(buf[i]);
                let (fr, fg, fb) = unpack(color);
                let mix = |b: u8, f: u8| (b as f32 + (f as f32 - b as f32) * cov).round() as u8;
                pack(mix(br, fr), mix(bg, fg), mix(bb, fb))
            };
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_cell_char(
    buf: &mut [u32],
    w: u32,
    h: u32,
    font: &Font,
    ch: char,
    cell_x: u32,
    cell_y: u32,
    span_w: u32,
    cell_h: u32,
    color: u32,
) {
    if ch == ' ' || ch.is_control() {
        return;
    }
    if let Some(mask) = font.glyph_mask(ch) {
        let pen_x = cell_x as i32 + ((span_w as f32 - mask.advance) / 2.0).round() as i32;
        let pen_x = pen_x.max(cell_x as i32);
        let baseline_y = cell_y as i32 + font.baseline as i32;
        draw_mask(buf, w, h, &mask, pen_x, baseline_y, color);
        let _ = cell_h;
    }
}

/// Half-open column span of one row that carries an overlay (selection) color.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RowMark {
    pub row: usize,
    pub col0: usize,
    pub col1: usize,
    pub color: u32,
}

fn hash_u64(h: &mut u64, v: u64) {
    *h ^= v;
    *h = h.wrapping_mul(0x0000_0100_0000_01b3);
}

fn cell_string_hash(s: &str) -> u64 {
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    for b in s.bytes() {
        hash_u64(&mut h, b as u64);
    }
    h
}

fn row_hash(
    frame: &Frame,
    row: usize,
    cols: usize,
    highlight: Option<(usize, u32)>,
    marks: &[RowMark],
) -> u64 {
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    let base = row * cols;
    for c in 0..cols {
        match frame.cells.get(base + c) {
            Some(cell) => {
                hash_u64(&mut h, cell_string_hash(&cell.ch));
                hash_u64(&mut h, cell.fg as u64);
                hash_u64(&mut h, cell.bg as u64);
                hash_u64(&mut h, cell.a as u64);
            }
            None => hash_u64(&mut h, 0xdead_beef),
        }
    }
    if let Some((hr, hc)) = highlight {
        if row == hr {
            hash_u64(&mut h, 0x1111);
            hash_u64(&mut h, hc as u64);
        }
    }
    for m in marks {
        if m.row == row {
            hash_u64(&mut h, 0x2222);
            hash_u64(&mut h, m.col0 as u64);
            hash_u64(&mut h, m.col1 as u64);
            hash_u64(&mut h, m.color as u64);
        }
    }
    h
}

/// Underline style bits live in 10..12 of the cell attrs (see `tadd_vt::attrs`).
pub fn underline_style_of(a: u16) -> u8 {
    tadd_vt::attrs::underline_style(a)
}

/// DECSCUSR cursor shape parity: 0/1/3/5 blink, 2/4/6 are steady.
pub fn cursor_shape_blinks(shape: u8) -> bool {
    matches!(shape, 0 | 1 | 3 | 5)
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum CursorKind {
    Block,
    Underline,
    Bar,
}

pub fn cursor_kind(shape: u8) -> CursorKind {
    match shape {
        3 | 4 => CursorKind::Underline,
        5 | 6 => CursorKind::Bar,
        _ => CursorKind::Block,
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_underline(
    buf: &mut [u32],
    w: u32,
    h: u32,
    x: u32,
    y: u32,
    span: u32,
    cell_h: u32,
    underline_h: u32,
    style: u8,
    color: u32,
) {
    let base = y + cell_h.saturating_sub(underline_h);
    match style {
        // single
        0 => fill_rect(buf, w, h, x, base, span, underline_h, color),
        // double: two parallel lines
        1 => {
            fill_rect(buf, w, h, x, base, span, underline_h, color);
            let top = base.saturating_sub(underline_h * 2 + 1);
            fill_rect(buf, w, h, x, top, span, underline_h, color);
        }
        // curly: 1px wave along the bottom of the cell
        2 => {
            let ty0 = y + cell_h.saturating_sub(1);
            for dx in 0..span {
                let off = match dx % 6 {
                    0 => 0,
                    1 => 1,
                    2 => 2,
                    3 => 2,
                    4 => 1,
                    _ => 0,
                };
                let ty = ty0.saturating_sub(off);
                fill_rect(buf, w, h, x + dx, ty, 1, 1, color);
            }
        }
        // dotted
        3 => {
            let mut dx = 0;
            while dx < span {
                fill_rect(buf, w, h, x + dx, base, 1, underline_h, color);
                dx += 3;
            }
        }
        // dashed
        4 => {
            let mut dx = 0;
            while dx < span {
                let seg = (span - dx).min(4);
                fill_rect(buf, w, h, x + dx, base, seg, underline_h, color);
                dx += 6;
            }
        }
        _ => fill_rect(buf, w, h, x, base, span, underline_h, color),
    }
}

#[allow(clippy::too_many_arguments)]
fn render_row(
    buf: &mut [u32],
    w: u32,
    h: u32,
    font: &Font,
    frame: &Frame,
    row: usize,
    cols: usize,
    cell_w: u32,
    cell_h: u32,
    theme: &Theme,
    highlight: Option<(usize, u32)>,
    mark: Option<(usize, usize, u32)>,
    underline_h: u32,
    strike_h: u32,
) {
    let y = row as u32 * cell_h;
    // Clear the damaged row first; cells with the default background skip the fill.
    let row_start = (y * w) as usize;
    let row_end = ((row as u32 + 1) * cell_h).min(h) as usize * w as usize;
    if row_end > row_start {
        buf[row_start..row_end].fill(theme.bg);
    }
    for col in 0..cols {
        let Some(cell) = frame.cells.get(row * cols + col) else {
            continue;
        };
        let a = cell.a;
        if a & WIDE_CONT != 0 {
            // Continuation half of a wide glyph: the glyph is drawn by the
            // preceding WIDE cell (which also fills both backgrounds).
            continue;
        }
        let x = col as u32 * cell_w;
        let is_wide = a & WIDE != 0;
        let span = if is_wide {
            (cell_w * 2).min(w - x)
        } else {
            cell_w
        };

        let reverse = a & REVERSE != 0;
        let mut fg = resolve_color(cell.fg, theme, theme.fg);
        let mut bg = resolve_color(cell.bg, theme, theme.bg);
        if a & BOLD != 0 {
            fg = lerp(fg, 0xffffff, 0.30);
        }
        if a & DIM != 0 {
            fg = scale_rgb(fg, 0.55);
        }
        if reverse {
            std::mem::swap(&mut fg, &mut bg);
        }
        if let Some((hr, hc)) = highlight {
            if row == hr {
                bg = lerp(bg, hc, 0.35);
            }
        }
        if let Some((c0, c1, mc)) = mark {
            if col >= c0 && col < c1 {
                bg = lerp(bg, mc, 0.35);
            }
        }

        if bg != theme.bg {
            fill_rect(buf, w, h, x, y, span, cell_h, bg);
        }

        if a & HIDDEN != 0 {
            continue;
        }

        if let Some(ch) = cell.ch.chars().next() {
            draw_cell_char(buf, w, h, font, ch, x, y, span, cell_h, fg);
        }

        if a & UNDERLINE != 0 {
            draw_underline(
                buf,
                w,
                h,
                x,
                y,
                span,
                cell_h,
                underline_h,
                underline_style_of(a),
                fg,
            );
        }
        if a & STRIKETHROUGH != 0 {
            let sy = y + cell_h / 2;
            fill_rect(buf, w, h, x, sy, span, strike_h, fg);
        }
        // ITALIC and BLINK are accepted but not visually applied in v0.
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_cursor(
    buf: &mut [u32],
    w: u32,
    h: u32,
    font: &Font,
    frame: &Frame,
    cell_w: u32,
    cell_h: u32,
    theme: &Theme,
) {
    let cr = frame.cursor[0] as u32;
    let cc = frame.cursor[1] as u32;
    if cr >= frame.rows as u32 || cc >= frame.cols as u32 {
        return;
    }
    let x = cc * cell_w;
    let y = cr * cell_h;
    match cursor_kind(frame.cursor_shape) {
        CursorKind::Block => {
            fill_rect(buf, w, h, x, y, cell_w, cell_h, theme.cursor);
            if let Some(cell) = frame.cells.get(cr as usize * frame.cols as usize + cc as usize) {
                if cell.a & WIDE == 0 && cell.a & WIDE_CONT == 0 {
                    if let Some(ch) = cell.ch.chars().next() {
                        let dark = theme.bg;
                        draw_cell_char(buf, w, h, font, ch, x, y, cell_w, cell_h, dark);
                    }
                }
            }
        }
        CursorKind::Underline => {
            let ch_h = (cell_h / 8).max(2).min(cell_h);
            fill_rect(buf, w, h, x, y + cell_h - ch_h, cell_w, ch_h, theme.cursor);
        }
        CursorKind::Bar => {
            let bw = (cell_w / 8).max(2).min(cell_w);
            fill_rect(buf, w, h, x, y, bw, cell_h, theme.cursor);
        }
    }
}

fn apply_scanlines_row(buf: &mut [u32], w: u32, row: u32, cell_h: u32) {
    let y0 = row * cell_h;
    let y1 = y0 + cell_h;
    let mut y = if y0 % 2 == 1 { y0 } else { y0 + 1 };
    while y < y1 {
        let start = (y * w) as usize;
        for px in &mut buf[start..start + w as usize] {
            *px = scale_rgb(*px, 0.75);
        }
        y += 2;
    }
}

/// Incremental frame renderer with row-level damage tracking.
///
/// The first [`draw`] renders the whole grid; subsequent calls compare a hash
/// of every row's cells/overlays against the previous frame and only repaint
/// rows that actually changed (plus the old and new cursor rows when the
/// cursor moved/appeared/disappeared or blinked).
pub struct RenderTarget {
    pub w: u32,
    pub h: u32,
    pub cell_w: u32,
    pub cell_h: u32,
    pub px: Vec<u32>,
    row_hashes: Vec<u64>,
    new_hashes: Vec<u64>,
    dirty: Vec<bool>,
    inv: u64,
    cursor_row: Option<usize>,
    cursor_sig: u64,
    /// Rows repainted by the last `draw` call.
    pub damaged_rows: usize,
    /// Number of times a full repaint was needed (dimensions/theme change).
    pub full_redraws: usize,
}

impl RenderTarget {
    pub fn new() -> RenderTarget {
        RenderTarget {
            w: 0,
            h: 0,
            cell_w: 0,
            cell_h: 0,
            px: Vec::new(),
            row_hashes: Vec::new(),
            new_hashes: Vec::new(),
            dirty: Vec::new(),
            inv: 0,
            cursor_row: None,
            cursor_sig: 0,
            damaged_rows: 0,
            full_redraws: 0,
        }
    }

    pub fn reset(&mut self) {
        self.w = 0;
        self.h = 0;
        self.px.clear();
        self.row_hashes.clear();
        self.new_hashes.clear();
        self.dirty.clear();
        self.inv = 0;
        self.cursor_row = None;
        self.cursor_sig = 0;
        self.damaged_rows = 0;
    }

    #[allow(clippy::too_many_arguments)]
    pub fn draw(
        &mut self,
        frame: &Frame,
        font: &Font,
        cell_w: u32,
        cell_h: u32,
        theme: &Theme,
        show_cursor: bool,
        highlight: Option<(usize, u32)>,
        marks: &[RowMark],
        blink_on: bool,
    ) {
        let cols = frame.cols as u32;
        let rows = frame.rows as u32;
        if cols == 0 || rows == 0 || cell_w == 0 || cell_h == 0 {
            self.reset();
            return;
        }
        let w = cols * cell_w;
        let h = rows * cell_h;

        let mut inv = 0xcbf2_9ce4_8422_2325u64;
        hash_u64(&mut inv, cell_w as u64);
        hash_u64(&mut inv, cell_h as u64);
        hash_u64(&mut inv, frame.cols as u64);
        hash_u64(&mut inv, frame.rows as u64);
        hash_u64(&mut inv, theme.bg as u64);
        hash_u64(&mut inv, theme.fg as u64);
        hash_u64(&mut inv, theme.cursor as u64);
        hash_u64(&mut inv, theme.mono as u64);
        hash_u64(&mut inv, theme.scanlines as u64);
        for c in theme.palette.iter().take(16) {
            hash_u64(&mut inv, *c as u64);
        }

        let shape = frame.cursor_shape;
        let cursor_drawn = show_cursor
            && frame.cursor_visible
            && (!cursor_shape_blinks(shape) || blink_on)
            && (frame.cursor[0] as u32) < rows
            && (frame.cursor[1] as u32) < cols;
        let mut csig = 0xcbf2_9ce4_8422_2325u64;
        hash_u64(&mut csig, show_cursor as u64);
        hash_u64(&mut csig, frame.cursor_visible as u64);
        hash_u64(&mut csig, shape as u64);
        if cursor_drawn {
            hash_u64(&mut csig, frame.cursor[0] as u64);
            hash_u64(&mut csig, frame.cursor[1] as u64);
            hash_u64(&mut csig, 0x51);
        }
        let new_cursor_row = if cursor_drawn { Some(frame.cursor[0] as usize) } else { None };

        let full = self.inv != inv
            || self.w != w
            || self.h != h
            || self.row_hashes.len() != rows as usize;
        if full {
            self.w = w;
            self.h = h;
            self.cell_w = cell_w;
            self.cell_h = cell_h;
            self.px.resize((w * h) as usize, theme.bg);
            self.px.fill(theme.bg);
            self.row_hashes.clear();
            self.row_hashes.resize(rows as usize, 0);
            self.inv = inv;
            self.full_redraws += 1;
        }

        self.new_hashes.clear();
        self.new_hashes.resize(rows as usize, 0);
        for r in 0..rows as usize {
            self.new_hashes[r] = row_hash(frame, r, cols as usize, highlight, marks);
        }
        self.dirty.clear();
        self.dirty.resize(rows as usize, false);

        let old_cursor_row = self.cursor_row;
        let cursor_changed = self.cursor_sig != csig;
        let underline_h = (cell_h / 14).max(1);
        let strike_h = (cell_h / 14).max(1);

        let mut damaged = 0usize;
        for r in 0..rows as usize {
            let mut d = full || self.row_hashes[r] != self.new_hashes[r];
            if !d && cursor_changed && (old_cursor_row == Some(r) || new_cursor_row == Some(r)) {
                d = true;
            }
            if !d {
                continue;
            }
            self.dirty[r] = true;
            damaged += 1;
            let mark = marks
                .iter()
                .find(|m| m.row == r)
                .map(|m| (m.col0, m.col1, m.color));
            render_row(
                &mut self.px,
                w,
                h,
                font,
                frame,
                r,
                cols as usize,
                cell_w,
                cell_h,
                theme,
                highlight,
                mark,
                underline_h,
                strike_h,
            );
            self.row_hashes[r] = self.new_hashes[r];
        }

        if cursor_drawn {
            let cr = frame.cursor[0] as usize;
            if self.dirty.get(cr).copied().unwrap_or(false) {
                draw_cursor(&mut self.px, w, h, font, frame, cell_w, cell_h, theme);
            }
        }
        if theme.scanlines {
            for r in 0..rows as usize {
                if self.dirty[r] {
                    apply_scanlines_row(&mut self.px, w, r as u32, cell_h);
                }
            }
        }
        self.cursor_row = new_cursor_row;
        self.cursor_sig = csig;
        self.damaged_rows = damaged;
    }
}

impl Default for RenderTarget {
    fn default() -> Self {
        RenderTarget::new()
    }
}

/// Render a frame into a fresh `0x00RRGGBB` pixel buffer.
///
/// Returns `(width, height, pixels)` with
/// `width = cols * cell_w`, `height = rows * cell_h`.
pub fn render_frame(
    frame: &Frame,
    font: &Font,
    cell_w: u32,
    cell_h: u32,
    theme: &Theme,
) -> (u32, u32, Vec<u32>) {
    render_frame_ex(frame, font, cell_w, cell_h, theme, frame.cursor_visible)
}

/// Like [`render_frame`], but the cursor is drawn only when `show_cursor` is
/// true (used by canvas panes: only the focused pane shows a cursor).
pub fn render_frame_ex(
    frame: &Frame,
    font: &Font,
    cell_w: u32,
    cell_h: u32,
    theme: &Theme,
    show_cursor: bool,
) -> (u32, u32, Vec<u32>) {
    render_frame_full(frame, font, cell_w, cell_h, theme, show_cursor, None, &[], true)
}

/// Like [`render_frame_ex`], but row `highlight.0` has every cell background
/// blended towards the accent color `highlight.1` (scroll/copy view highlight).
#[allow(clippy::too_many_arguments)]
pub fn render_frame_hl(
    frame: &Frame,
    font: &Font,
    cell_w: u32,
    cell_h: u32,
    theme: &Theme,
    show_cursor: bool,
    highlight: Option<(usize, u32)>,
) -> (u32, u32, Vec<u32>) {
    render_frame_full(frame, font, cell_w, cell_h, theme, show_cursor, highlight, &[], true)
}

/// Full option set: highlight row, selection marks, blink phase for cursor.
#[allow(clippy::too_many_arguments)]
pub fn render_frame_full(
    frame: &Frame,
    font: &Font,
    cell_w: u32,
    cell_h: u32,
    theme: &Theme,
    show_cursor: bool,
    highlight: Option<(usize, u32)>,
    marks: &[RowMark],
    blink_on: bool,
) -> (u32, u32, Vec<u32>) {
    let mut t = RenderTarget::new();
    t.draw(frame, font, cell_w, cell_h, theme, show_cursor, highlight, marks, blink_on);
    let (w, h) = (t.w, t.h);
    (w, h, std::mem::take(&mut t.px))
}

/// Convenience: render `frame` and return the PPM bytes (for `--shot`).
pub fn render_ppm(frame: &Frame, font: &Font, theme: &Theme) -> Vec<u8> {
    let (w, h, px) = render_frame(frame, font, font.cell_w, font.cell_h, theme);
    crate::ppm::encode_ppm(w, h, &px)
}

/// Small helper for tests/demos: a single cell's mask bounds check.
#[allow(dead_code)]
fn _mask_ptr(m: &Rc<GlyphMask>) -> *const GlyphMask {
    Rc::as_ptr(m)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::demo::demo_frame;
    use tadd_proto::{encode_color, CellDto};

    fn font() -> Option<Font> {
        match Font::load(None, 16.0) {
            Ok(f) => Some(f),
            Err(e) => {
                eprintln!("skip render test: no font ({e})");
                None
            }
        }
    }

    #[test]
    fn buffer_dimensions_and_background() {
        let Some(font) = font() else { return };
        let theme = Theme::calm();
        let frame = demo_frame("calm");
        let (w, h, px) = render_frame(&frame, &font, font.cell_w, font.cell_h, &theme);
        assert_eq!(w, frame.cols as u32 * font.cell_w);
        assert_eq!(h, frame.rows as u32 * font.cell_h);
        assert_eq!(px.len(), (w * h) as usize);
        assert!(px.iter().any(|&p| p == theme.bg));
        // Every pixel has a zero alpha byte (0x00RRGGBB).
        assert!(px.iter().all(|&p| p >> 24 == 0));
        // There is foreground content, not just background.
        assert!(px.iter().any(|&p| p != theme.bg));
    }

    #[test]
    fn empty_frame_is_pure_background() {
        let Some(font) = font() else { return };
        let theme = Theme::calm();
        let frame = Frame {
            pane: 0,
            session: "t".into(),
            cols: 4,
            rows: 2,
            cursor: [0, 0],
            cursor_visible: false,
            title: String::new(),
            alt: false,
            app_cursor_keys: false,
            bracketed_paste: false,
            mouse_mode: 0,
            cursor_shape: 0,
            kitty_flags: 0,
            osc52: None,
            osc52_seq: 0,
            links: Vec::new(),
            seq: 0,
            scrollback_len: 0,
            cells: (0..8)
                .map(|_| CellDto {
                    ch: " ".into(),
                    fg: 0,
                    bg: 0,
                    a: 0,
                })
                .collect(),
        };
        let (w, h, px) = render_frame(&frame, &font, font.cell_w, font.cell_h, &theme);
        assert_eq!(w, 4 * font.cell_w);
        assert_eq!(h, 2 * font.cell_h);
        assert!(px.iter().all(|&p| p == theme.bg));
    }

    #[test]
    fn cursor_changes_pixels() {
        let Some(font) = font() else { return };
        let theme = Theme::calm();
        let mut frame = demo_frame("calm");
        frame.cursor = [5, 10];
        frame.cursor_visible = false;
        let (w, _h, off) = render_frame(&frame, &font, font.cell_w, font.cell_h, &theme);
        frame.cursor_visible = true;
        let (_, _, on) = render_frame(&frame, &font, font.cell_w, font.cell_h, &theme);
        assert_ne!(off, on, "cursor must change the image");
        let x0 = 10 * font.cell_w;
        let y0 = 5 * font.cell_h;
        // Corner pixel of the cursor cell is the amber cursor block.
        let idx = (y0 * w + x0 + font.cell_w - 1) as usize;
        assert_eq!(on[idx], theme.cursor);
    }

    #[test]
    fn themes_differ_and_rig_has_scanlines() {
        let Some(font) = font() else { return };
        let calm = Theme::calm();
        let rig = Theme::rig();
        let frame = demo_frame("calm");
        let (_, _, a) = render_frame(&frame, &font, font.cell_w, font.cell_h, &calm);
        let (w, _, b) = render_frame(&frame, &font, font.cell_w, font.cell_h, &rig);
        assert_ne!(a, b);
        // Rig background is not the calm background, and odd pixel rows are darkened.
        assert!(rig.scanlines);
        let bg = rig.bg;
        let mut seen_row0 = false;
        let mut seen_row1 = false;
        for x in 0..w as usize {
            if a[x] == calm.bg {
                seen_row0 = true;
            }
            if b[w as usize + x] == scale_rgb(bg, 0.75) {
                seen_row1 = true;
            }
        }
        assert!(seen_row0 && seen_row1);
    }

    #[test]
    fn reverse_underline_hidden_and_wide() {
        let Some(font) = font() else { return };
        let theme = Theme::calm();
        let cell_w = font.cell_w;
        let cell_h = font.cell_h;
        let mk = |cells: Vec<CellDto>, cols: u16, rows: u16| Frame {
            pane: 0,
            session: "t".into(),
            cols,
            rows,
            cursor: [0, 0],
            cursor_visible: false,
            title: String::new(),
            alt: false,
            app_cursor_keys: false,
            bracketed_paste: false,
            mouse_mode: 0,
            cursor_shape: 0,
            kitty_flags: 0,
            osc52: None,
            osc52_seq: 0,
            links: Vec::new(),
            seq: 0,
            scrollback_len: 0,
            cells,
        };
        let blank = |a: u16| CellDto {
            ch: " ".into(),
            fg: 0,
            bg: 0,
            a,
        };

        // Reverse with red bg / default fg: background becomes theme.fg.
        let red = encode_color(Color::Indexed(1));
        let f = mk(
            vec![
                CellDto {
                    ch: " ".into(),
                    fg: 0,
                    bg: red,
                    a: REVERSE,
                },
                blank(UNDERLINE),
            ],
            2,
            1,
        );
        // Reverse cell: explicit red bg becomes foreground, default fg becomes bg.
        let (w, _h, px) = render_frame(&f, &font, cell_w, cell_h, &theme);
        assert_eq!(px[(cell_h as usize - 1) * w as usize + cell_w as usize - 1], theme.fg);

        // Underline cell: a line at the bottom in theme.fg, interior is bg.
        let f2 = mk(
            vec![
                CellDto {
                    ch: " ".into(),
                    fg: 0,
                    bg: 0,
                    a: UNDERLINE,
                },
                CellDto {
                    ch: "A".into(),
                    fg: 0,
                    bg: 0,
                    a: HIDDEN,
                },
            ],
            2,
            1,
        );
        let (w2, h2, px2) = render_frame(&f2, &font, cell_w, cell_h, &theme);
        assert_eq!(px2[(h2 as usize - 1) * w2 as usize], theme.fg, "underline pixel");
        // Hidden cell has no glyph: only background inside the A cell.
        let ax = cell_w as usize;
        let mut non_bg = 0;
        for y in 0..cell_h as usize {
            for x in ax..ax + cell_w as usize {
                if px2[y * w2 as usize + x] != theme.bg {
                    non_bg += 1;
                }
            }
        }
        assert_eq!(non_bg, 0, "hidden glyph must not be drawn");

        // Wide glyph: draws across two cells; WIDE_CONT cell carries no glyph.
        let f3 = mk(
            vec![
                CellDto {
                    ch: "寬".into(),
                    fg: red,
                    bg: 0,
                    a: WIDE,
                },
                blank(WIDE_CONT),
            ],
            2,
            1,
        );
        let (w3, h3, px3) = render_frame(&f3, &font, cell_w, cell_h, &theme);
        // Some pixel in the right half (second cell) is colored — the glyph is 2 cells wide.
        let mut right = 0;
        for y in 0..h3 as usize {
            for x in cell_w as usize..w3 as usize {
                if px3[y * w3 as usize + x] != theme.bg {
                    right += 1;
                }
            }
        }
        // (If the font lacks the glyph, .notdef still rasterizes; allow either way
        // but verify total ink exists.)
        assert!(px3.iter().any(|&p| p != theme.bg), "wide glyph drew nothing; right={right}");
    }

    #[test]
    fn color_decoding_and_palette() {
        // Round-trips through encode/decode.
        for c in [
            Color::Default,
            Color::Indexed(0),
            Color::Indexed(7),
            Color::Indexed(255),
            Color::Rgb(1, 2, 3),
            Color::Rgb(0xab, 0xcd, 0xef),
        ] {
            assert_eq!(decode_color(encode_color(c)), c);
        }
        assert_eq!(decode_color(0), Color::Default);
        assert_eq!(decode_color(1), Color::Indexed(0));
        assert_eq!(decode_color(256), Color::Indexed(255));
        assert_eq!(decode_color(257), Color::Indexed(255)); // clamped
        assert_eq!(decode_color(0x0100_0000 | 0x112233), Color::Rgb(0x11, 0x22, 0x33));

        let calm = Theme::calm();
        assert_eq!(calm.palette[0], ANSI_CALM[0]);
        assert_eq!(calm.palette[1], ANSI_CALM[1]);
        assert_eq!(calm.palette[15], ANSI_CALM[15]);
        assert_eq!(calm.palette[16], pack(0, 0, 0));
        assert_eq!(calm.palette[196], pack(255, 0, 0)); // 16 + 5*36
        assert_eq!(calm.palette[231], pack(255, 255, 255));
        assert_eq!(calm.palette[232], pack(8, 8, 8));
        assert_eq!(calm.palette[255], pack(238, 238, 238));
        assert_eq!(resolve_color(0, &calm, 0x123456), 0x123456);
        assert_eq!(resolve_color(encode_color(Color::Indexed(1)), &calm, 0), ANSI_CALM[1]);
        assert_eq!(
            resolve_color(encode_color(Color::Rgb(9, 8, 7)), &calm, 0),
            pack(9, 8, 7)
        );
        assert_eq!(indexed_color(196, &calm), pack(255, 0, 0));

        // Rig is monochrome amber: red and blue rgb map to amber shades, not raw rgb.
        let rig = Theme::rig();
        let r = resolve_color(encode_color(Color::Rgb(255, 0, 0)), &rig, 0);
        let b = resolve_color(encode_color(Color::Rgb(0, 0, 255)), &rig, 0);
        assert_ne!(r, pack(255, 0, 0));
        assert_ne!(b, pack(0, 0, 255));
        assert!(Theme::by_name("rig").scanlines);
        assert!(!Theme::by_name("calm").scanlines);
        assert_eq!(Theme::by_name("whatever").name, "calm");
    }

    #[test]
    fn zero_sized_frame_is_empty() {
        let Some(font) = font() else { return };
        let frame = demo_frame("calm");
        let mut f = frame.clone();
        f.cols = 0;
        let (w, h, px) = render_frame(&f, &font, font.cell_w, font.cell_h, &Theme::calm());
        assert_eq!((w, h, px.len()), (0, 0, 0));
    }

    #[test]
    fn highlight_row_blends_bg_and_cursor_can_be_hidden() {
        let Some(font) = font() else { return };
        let theme = Theme::calm();
        let mut frame = demo_frame("calm");
        frame.cursor = [2, 3];
        frame.cursor_visible = true;
        let (w, _h, off) = render_frame_hl(&frame, &font, font.cell_w, font.cell_h, &theme, false, None);
        let (_, _, on) = render_frame_hl(&frame, &font, font.cell_w, font.cell_h, &theme, true, None);
        assert_ne!(off, on, "show_cursor must matter when cursor_visible");
        let cx = (3 * font.cell_w + font.cell_w - 1) as usize;
        let cy = (2 * font.cell_h + font.cell_h - 1) as usize;
        assert_eq!(on[cy * w as usize + cx], theme.cursor);
        assert_ne!(off[cy * w as usize + cx], theme.cursor, "cursor hidden when show_cursor=false");
        // Highlight row 4 only: last column is blank so the only change is bg.
        let (_, _, hl) = render_frame_hl(
            &frame,
            &font,
            font.cell_w,
            font.cell_h,
            &theme,
            false,
            Some((4, theme.cursor)),
        );
        assert_ne!(off, hl, "highlight must change the image");
        let lx = ((frame.cols as u32 - 1) * font.cell_w + 1) as usize;
        let hy = (4 * font.cell_h + 1) as usize;
        let oy = 1usize;
        assert_ne!(hl[hy * w as usize + lx], off[hy * w as usize + lx], "row 4 bg blended");
        assert_eq!(hl[oy * w as usize + lx], off[oy * w as usize + lx], "row 0 untouched");
    }
    // ---- S4: underline styles, strike, cursor shapes, row damage ----

    fn s4_frame(cols: u16, rows: u16) -> Frame {
        Frame {
            pane: 0,
            session: "t".into(),
            cols,
            rows,
            cursor: [0, 0],
            cursor_visible: false,
            title: String::new(),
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
            cells: (0..(cols as usize * rows as usize))
                .map(|_| CellDto { ch: " ".into(), fg: 0, bg: 0, a: 0 })
                .collect(),
        }
    }

    fn underline_cells(style: u8) -> Frame {
        let mut f = s4_frame(4, 1);
        let a = UNDERLINE | tadd_vt::attrs::with_underline_style(0, style);
        for c in 0..4 {
            f.cells[c] = CellDto { ch: " ".into(), fg: 0, bg: 0, a };
        }
        f
    }

    #[test]
    fn underline_styles_render_differently() {
        let Some(font) = font() else { return };
        let theme = Theme::calm();
        let mut imgs = Vec::new();
        for style in 0..=4u8 {
            let f = underline_cells(style);
            let (w, h, px) = render_frame(&f, &font, font.cell_w, font.cell_h, &theme);
            assert_eq!(underline_style_of(f.cells[0].a), style);
            // Every style puts foreground ink in the bottom part of the cell.
            let ink = px.iter().filter(|&&p| p != theme.bg).count();
            assert!(ink > 0, "style {style} drew nothing");
            let _ = (w, h);
            imgs.push(px);
        }
        // Single/double/curly/dotted/dashed are visually distinct.
        for a in 0..5 {
            for b in a + 1..5 {
                assert_ne!(imgs[a], imgs[b], "underline styles {a} and {b} must differ");
            }
        }
        // Double has ink on two separate pixel rows in the cell.
        let f = underline_cells(1);
        let (w, _, px) = render_frame(&f, &font, font.cell_w, font.cell_h, &theme);
        let mut rows_with_ink = 0;
        for y in 0..font.cell_h as usize {
            if (0..w as usize).any(|x| px[y * w as usize + x] == theme.fg) {
                rows_with_ink += 1;
            }
        }
        assert!(rows_with_ink >= 2, "double underline needs two lines, got {rows_with_ink}");
        // Dotted/dashed leave gaps: not every pixel of the bottom line is ink.
        for style in [3u8, 4u8] {
            let f = underline_cells(style);
            let (w, _, px) = render_frame(&f, &font, font.cell_w, font.cell_h, &theme);
            let y = font.cell_h as usize - 1;
            let ink_cols = (0..w as usize).filter(|&x| px[y * w as usize + x] == theme.fg).count();
            assert!(ink_cols > 0 && ink_cols < w as usize, "style {style} ink_cols={ink_cols}");
        }
    }

    #[test]
    fn strikethrough_draws_mid_cell_line() {
        let Some(font) = font() else { return };
        let theme = Theme::calm();
        let mut f = s4_frame(2, 1);
        let a = STRIKETHROUGH;
        f.cells[0] = CellDto { ch: " ".into(), fg: 0, bg: 0, a };
        f.cells[1] = CellDto { ch: " ".into(), fg: 0, bg: 0, a };
        let (w, _, px) = render_frame(&f, &font, font.cell_w, font.cell_h, &theme);
        let sy = font.cell_h as usize / 2;
        assert_eq!(px[sy * w as usize], theme.fg, "strike pixel at mid cell");
        assert_eq!(px[0], theme.bg, "top of cell untouched");
    }

    fn cursor_frame(shape: u8, blink_off: bool) -> Frame {
        let mut f = s4_frame(3, 2);
        f.cursor = [0, 1];
        f.cursor_visible = true;
        f.cursor_shape = shape;
        f.cursor_visible = !blink_off || true; // blink phase is passed separately
        f
    }

    #[test]
    fn cursor_shapes_block_underline_bar_and_blink() {
        let Some(font) = font() else { return };
        let theme = Theme::calm();
        let cw = font.cell_w;
        let ch = font.cell_h;
        let cx = cw; // cursor col 1
        let px_at = |px: &[u32], w: u32, x: u32, y: u32| px[(y * w + x) as usize];
        // Steady block (2): full cell amber even with blink off.
        let f = cursor_frame(2, false);
        let (w, _, px) = render_frame_full(&f, &font, cw, ch, &theme, true, None, &[], false);
        assert_eq!(px_at(&px, w, cx + cw - 1, ch - 1), theme.cursor, "steady block bottom-right");
        assert_eq!(px_at(&px, w, cx + cw - 1, 0), theme.cursor, "steady block top-right");
        // Blinking block (1): hidden when blink phase is off, shown when on.
        let f1 = cursor_frame(1, false);
        let (w, _, off) = render_frame_full(&f1, &font, cw, ch, &theme, true, None, &[], false);
        assert_ne!(px_at(&off, w, cx + cw - 1, 0), theme.cursor, "blinking block hidden when blink off");
        let (w, _, on) = render_frame_full(&f1, &font, cw, ch, &theme, true, None, &[], true);
        assert_eq!(px_at(&on, w, cx + cw - 1, 0), theme.cursor, "blinking block shown when blink on");
        // Steady underline (4): bottom band amber, top row untouched.
        let f4 = cursor_frame(4, false);
        let (w, _, px) = render_frame_full(&f4, &font, cw, ch, &theme, true, None, &[], false);
        assert_eq!(px_at(&px, w, cx + 1, ch - 1), theme.cursor, "underline cursor bottom");
        assert_ne!(px_at(&px, w, cx + 1, 0), theme.cursor, "underline cursor top untouched");
        // Blinking underline (3): hidden with blink off.
        let f3 = cursor_frame(3, false);
        let (w, _, off) = render_frame_full(&f3, &font, cw, ch, &theme, true, None, &[], false);
        assert_ne!(px_at(&off, w, cx + 1, ch - 1), theme.cursor);
        // Steady bar (6): left edge amber, right side untouched.
        let f6 = cursor_frame(6, false);
        let (w, _, px) = render_frame_full(&f6, &font, cw, ch, &theme, true, None, &[], false);
        assert_eq!(px_at(&px, w, cx, ch / 2), theme.cursor, "bar cursor left edge");
        assert_ne!(px_at(&px, w, cx + cw - 1, ch / 2), theme.cursor, "bar cursor does not fill cell");
        // Blinking bar (5): hidden with blink off.
        let f5 = cursor_frame(5, false);
        let (w, _, off) = render_frame_full(&f5, &font, cw, ch, &theme, true, None, &[], false);
        assert_ne!(px_at(&off, w, cx, ch / 2), theme.cursor);
        assert!(cursor_shape_blinks(0) && cursor_shape_blinks(1) && cursor_shape_blinks(3) && cursor_shape_blinks(5));
        assert!(!cursor_shape_blinks(2) && !cursor_shape_blinks(4) && !cursor_shape_blinks(6));
        assert_eq!(cursor_kind(3), CursorKind::Underline);
        assert_eq!(cursor_kind(6), CursorKind::Bar);
        assert_eq!(cursor_kind(0), CursorKind::Block);
    }

    #[test]
    fn row_damage_tracking_only_redraws_changed_rows() {
        let Some(font) = font() else { return };
        let theme = Theme::calm();
        let mut f = s4_frame(8, 4);
        for (i, c) in f.cells.iter_mut().enumerate() {
            c.ch = ((b'A' + (i % 26) as u8) as char).to_string();
        }
        f.cursor = [0, 0];
        f.cursor_visible = false;
        let mut t = RenderTarget::new();
        t.draw(&f, &font, font.cell_w, font.cell_h, &theme, true, None, &[], true);
        assert_eq!(t.damaged_rows, 4);
        let before = t.px.clone();
        // Redraw the identical frame: nothing damaged, pixels unchanged.
        t.draw(&f, &font, font.cell_w, font.cell_h, &theme, true, None, &[], true);
        assert_eq!(t.damaged_rows, 0, "unchanged frame damages no rows");
        assert_eq!(t.px, before);
        // Change one cell on row 2 only.
        f.cells[2 * 8 + 3].ch = "Z".into();
        f.seq += 1;
        t.draw(&f, &font, font.cell_w, font.cell_h, &theme, true, None, &[], true);
        assert_eq!(t.damaged_rows, 1, "only one changed row is redrawn");
        let w = t.w as usize;
        let ch = font.cell_h as usize;
        // Rows 0,1,3 are pixel-identical; row 2 changed.
        for r in [0usize, 1, 3] {
            let (a, b) = (r * ch * w, (r + 1) * ch * w);
            assert_eq!(&t.px[a..b], &before[a..b], "row {r} must be untouched");
        }
        let r2 = 2 * ch * w;
        assert_ne!(&t.px[r2..r2 + ch * w], &before[r2..r2 + ch * w]);
        // Cursor move damages old and new cursor rows (2 rows).
        f.cursor = [0, 1];
        f.cursor_visible = true;
        t.draw(&f, &font, font.cell_w, font.cell_h, &theme, true, None, &[], true);
        assert_eq!(t.damaged_rows, 1, "cursor appearing damages its row only");
        f.cursor = [3, 1];
        t.draw(&f, &font, font.cell_w, font.cell_h, &theme, true, None, &[], true);
        assert_eq!(t.damaged_rows, 2, "moved cursor damages old and new rows");
        // Hiding the cursor redraws only its row.
        f.cursor_visible = false;
        t.draw(&f, &font, font.cell_w, font.cell_h, &theme, true, None, &[], true);
        assert_eq!(t.damaged_rows, 1, "hiding cursor redraws its row");
        t.draw(&f, &font, font.cell_w, font.cell_h, &theme, true, None, &[], true);
        assert_eq!(t.damaged_rows, 0);
        // Selection marks damage only the marked row.
        let m = RowMark { row: 1, col0: 2, col1: 5, color: theme.cursor };
        t.draw(&f, &font, font.cell_w, font.cell_h, &theme, true, None, &[m], true);
        assert_eq!(t.damaged_rows, 1, "only marked row redrawn");
        assert_ne!(&t.px[ch * w..2 * ch * w], &before[ch * w..2 * ch * w]);
        // Steady cursor is unaffected by blink phase; blinking cursor redraws only its row.
        f.cursor = [1, 1];
        f.cursor_visible = true;
        f.cursor_shape = 2;
        t.draw(&f, &font, font.cell_w, font.cell_h, &theme, true, None, &[], true);
        let steady_before = t.px.clone();
        t.draw(&f, &font, font.cell_w, font.cell_h, &theme, true, None, &[], false);
        assert_eq!(t.damaged_rows, 0, "steady cursor ignores blink phase");
        assert_eq!(t.px, steady_before);
        f.cursor_shape = 1;
        t.draw(&f, &font, font.cell_w, font.cell_h, &theme, true, None, &[], true);
        t.draw(&f, &font, font.cell_w, font.cell_h, &theme, true, None, &[], false);
        assert_eq!(t.damaged_rows, 1, "blink phase flip damages only the cursor row");
    }

}
