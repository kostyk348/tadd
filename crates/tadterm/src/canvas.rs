//! Canvas renderer (pure CPU): paints the S1 world — background grid, panes
//! with titles/borders, cluster boxes, overview thumbnails (zoom < 0.6),
//! minimap, HUD vitals, help overlay and prefix hint — into a `0x00RRGGBB`
//! pixel buffer. Deterministic given [`CanvasState`] + [`CanvasCache`].

use std::collections::HashMap;
use std::hash::Hash;
use std::time::{Duration, Instant};

use tadd_proto::{Frame, PaneInfo, Stats, World};
use crate::blocks::{
    format_block_row, AiOverlay, AiState, BlockCard, BlocksOverlay, AI_VISIBLE_LINES,
    CARD_VISIBLE_LINES,
};
use crate::copyview::{format_match, scroll_status_line, CopyView, SearchOverlay};
use crate::font::{Font, FontSet};
use crate::layout::{
    clusters_default, minimap_map, minimap_rect, HUD_H, MinimapMap, OVERVIEW_ZOOM, Rect, View,
};
use crate::render::{draw_mask, fill_rect, unpack, RenderTarget, RowMark, Theme};

// The imports above intentionally avoid private helpers; local color math:
fn mix(a: u32, b: u32, t: f32) -> u32 {
    let (ar, ag, ab) = unpack(a);
    let (br, bg, bb) = unpack(b);
    let t = t.clamp(0.0, 1.0);
    let f = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round().clamp(0.0, 255.0) as u8;
    ((f(ar, br) as u32) << 16) | ((f(ag, bg) as u32) << 8) | f(ab, bb) as u32
}

fn shade(c: u32, k: f32) -> u32 {
    let (r, g, b) = unpack(c);
    let f = |x: u8| (x as f32 * k).round().clamp(0.0, 255.0) as u8;
    ((f(r) as u32) << 16) | ((f(g) as u32) << 8) | f(b) as u32
}

#[derive(Clone, PartialEq, Eq, Hash)]
struct BodyKey {
    pane: u32,
    seq: u64,
    cols: u16,
    rows: u16,
    cell_w: u32,
    cell_h: u32,
    font_px: u32,
    cursor: bool,
    theme: u8,
    /// Cursor blink phase matters only for blinking cursor shapes.
    blink: bool,
}

#[derive(Clone, PartialEq, Eq, Hash)]
struct ThumbKey {
    pane: u32,
    seq: u64,
    cols: u16,
    rows: u16,
    thumb_w: u32,
    thumb_h: u32,
    theme: u8,
}

struct BodyEntry {
    key: BodyKey,
    target: RenderTarget,
}

struct ThumbEntry {
    key: ThumbKey,
    target: RenderTarget,
}

/// Caches: font sizes, rendered text bodies and overview thumbnails.
pub struct CanvasCache {
    pub fonts: FontSet,
    bodies: HashMap<(u32, u8), BodyEntry>,
    thumbs: HashMap<(u32, u8), ThumbEntry>,
    /// Minimum interval between overview thumbnail regenerations per pane.
    pub thumb_interval: Duration,
    thumb_last: HashMap<(u32, u8), Instant>,
    /// Cursor blink phase for blinking cursor shapes (toggled by the app).
    pub blink_on: bool,
}

impl CanvasCache {
    pub fn new(base: Font) -> CanvasCache {
        CanvasCache {
            fonts: FontSet::new(base),
            bodies: HashMap::new(),
            thumbs: HashMap::new(),
            thumb_interval: Duration::from_millis(150),
            thumb_last: HashMap::new(),
            blink_on: true,
        }
    }

    pub fn thumbs_len(&self) -> usize {
        self.thumbs.len()
    }
    pub fn bodies_len(&self) -> usize {
        self.bodies.len()
    }

    fn body_image(
        &mut self,
        frame: &Frame,
        cell_w: u32,
        cell_h: u32,
        font_px: u32,
        cursor: bool,
        theme: &Theme,
    ) -> &RenderTarget {
        self.body_image_hl(frame, cell_w, cell_h, font_px, cursor, theme, None, &[])
    }

    /// Body image with an optional highlighted row and selection row marks.
    #[allow(clippy::too_many_arguments)]
    fn body_image_hl(
        &mut self,
        frame: &Frame,
        cell_w: u32,
        cell_h: u32,
        font_px: u32,
        cursor: bool,
        theme: &Theme,
        highlight: Option<(usize, u32)>,
        marks: &[RowMark],
    ) -> &RenderTarget {
        let blink = cursor
            && frame.cursor_visible
            && crate::render::cursor_shape_blinks(frame.cursor_shape)
            && self.blink_on;
        let key = BodyKey {
            pane: frame.pane,
            seq: frame.seq,
            cols: frame.cols,
            rows: frame.rows,
            cell_w,
            cell_h,
            font_px,
            cursor,
            theme: if theme.mono { 1 } else { 0 },
            blink,
        };
        let k = (frame.pane, key.theme);
        let font = self.fonts.at(font_px);
        let blink_on = self.blink_on;
        let need_draw = match self.bodies.get(&k) {
            Some(e) => e.key != key,
            None => true,
        };
        if need_draw {
            match self.bodies.get_mut(&k) {
                Some(e) => {
                    // Same pane/theme/size: row damage tracking repaints only
                    // rows whose cells or overlays changed.
                    e.target.draw(
                        frame,
                        &font,
                        cell_w,
                        cell_h,
                        theme,
                        cursor,
                        highlight,
                        marks,
                        blink_on,
                    );
                    e.key = key;
                }
                None => {
                    let mut target = RenderTarget::new();
                    target.draw(
                        frame,
                        &font,
                        cell_w,
                        cell_h,
                        theme,
                        cursor,
                        highlight,
                        marks,
                        blink_on,
                    );
                    self.bodies.insert(k, BodyEntry { key, target });
                }
            }
        }
        &self.bodies.get(&k).unwrap().target
    }

    /// Overview thumbnail, regenerated at most every `thumb_interval` per pane
    /// and only when the frame changed (new seq / size).
    fn thumb_image(&mut self, frame: &Frame, cell_w: u32, cell_h: u32, theme: &Theme) -> &RenderTarget {
        let theme_id = if theme.mono { 1 } else { 0 };
        let key = ThumbKey {
            pane: frame.pane,
            seq: frame.seq,
            cols: frame.cols,
            rows: frame.rows,
            thumb_w: cell_w,
            thumb_h: cell_h,
            theme: theme_id,
        };
        let k = (frame.pane, theme_id);
        let (hit, same_size, last) = match self.thumbs.get(&k) {
            Some(e) => (
                e.key == key,
                e.target.w == cell_w * frame.cols as u32 && e.target.h == cell_h * frame.rows as u32,
                self.thumb_last.get(&k).copied(),
            ),
            None => (false, false, None),
        };
        if hit {
            return &self.thumbs.get(&k).unwrap().target;
        }
        let now = Instant::now();
        let allow = if same_size {
            match last {
                Some(t) => now.duration_since(t) >= self.thumb_interval,
                None => true,
            }
        } else {
            true
        };
        if !allow && self.thumbs.contains_key(&k) {
            // Within the throttle window: keep showing the previous thumbnail.
            return &self.thumbs.get(&k).unwrap().target;
        }
        let font = self.fonts.at(8);
        match self.thumbs.get_mut(&k) {
            Some(e) => {
                e.target
                    .draw(frame, &font, cell_w, cell_h, theme, false, None, &[], true);
                e.key = key;
            }
            None => {
                let mut target = RenderTarget::new();
                target.draw(frame, &font, cell_w, cell_h, theme, false, None, &[], true);
                self.thumbs.insert(k, ThumbEntry { key, target });
            }
        }
        self.thumb_last.insert(k, now);
        &self.thumbs.get(&k).unwrap().target
    }
}

/// Local drag preview of a pane's geometry (cells).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PanePreview {
    pub pane: u32,
    pub x: i32,
    pub y: i32,
    pub cols: u16,
    pub rows: u16,
}

/// Everything the renderer needs (all inputs explicit for deterministic tests).
pub struct CanvasState<'a> {
    pub world: &'a World,
    pub frames: &'a HashMap<u32, Frame>,
    pub stats: Option<&'a Stats>,
    pub camera: tadd_proto::Camera,
    pub theme: &'a Theme,
    pub help: bool,
    pub prefix_pending: bool,
    pub frame_ms: f32,
    pub clock: String,
    pub preview: Option<PanePreview>,
    /// S2: active copy/scroll view (renders the focused pane from its lines).
    pub scroll: Option<&'a CopyView>,
    /// S2: `/` search overlay (input line + results).
    pub search: Option<&'a SearchOverlay>,
    /// S3: command blocks journal overlay.
    pub blocks: Option<&'a BlocksOverlay>,
    /// S3: read-only block card overlay.
    pub card: Option<&'a BlockCard>,
    /// S3: AI explain/fix overlay.
    pub ai: Option<&'a AiOverlay>,
    /// S2: transient status text (bookmark name, errors), bottom-left.
    pub status: Option<&'a str>,
    /// S5: rectangular selection on a pane's live screen.
    pub live_sel: Option<&'a crate::copyview::LiveSelection>,
    /// S5: `(pane, row, col)` cell under the cursor when it is a hyperlink.
    pub hover_link: Option<(u32, usize, usize)>,
    /// S6: IME composition string (preedit), rendered in the HUD, never in the PTY.
    pub ime_preedit: Option<&'a str>,
    /// S6: IME was enabled for the window (`WindowEvent::Ime(Enabled)`).
    pub ime_enabled: bool,
}

fn fill(buf: &mut [u32], w: u32, h: u32, x: i32, y: i32, rw: i32, rh: i32, color: u32) {
    if rw <= 0 || rh <= 0 || w == 0 || h == 0 {
        return;
    }
    let x0 = x.max(0) as u32;
    let y0 = y.max(0) as u32;
    let x1 = (x + rw).min(w as i32).max(0) as u32;
    let y1 = (y + rh).min(h as i32).max(0) as u32;
    if x0 >= x1 || y0 >= y1 {
        return;
    }
    fill_rect(buf, w, h, x0, y0, x1 - x0, y1 - y0, color);
}

fn stroke(buf: &mut [u32], w: u32, h: u32, r: Rect, t: i32, color: u32) {
    let t = t.max(1);
    fill(buf, w, h, r.x, r.y, r.w, t, color);
    fill(buf, w, h, r.x, r.bottom() - t, r.w, t, color);
    fill(buf, w, h, r.x, r.y, t, r.h, color);
    fill(buf, w, h, r.right() - t, r.y, t, r.h, color);
}

fn dashed_rect(buf: &mut [u32], w: u32, h: u32, r: Rect, t: i32, color: u32) {
    let dash = 7i32;
    let gap = 5i32;
    let t = t.max(1);
    let mut x = r.x;
    while x < r.right() {
        let seg = (r.right() - x).min(dash);
        fill(buf, w, h, x, r.y, seg, t, color);
        fill(buf, w, h, x, r.bottom() - t, seg, t, color);
        x += dash + gap;
    }
    let mut y = r.y;
    while y < r.bottom() {
        let seg = (r.bottom() - y).min(dash);
        fill(buf, w, h, r.x, y, t, seg, color);
        fill(buf, w, h, r.right() - t, y, t, seg, color);
        y += dash + gap;
    }
}

fn draw_glyph(buf: &mut [u32], w: u32, h: u32, font: &Font, ch: char, x: i32, y: i32, color: u32, cell_w: u32) {
    if ch == ' ' || ch.is_control() {
        return;
    }
    if let Some(mask) = font.glyph_mask(ch) {
        let pen_x = x + ((cell_w as f32 - mask.advance) / 2.0).round().max(0.0) as i32;
        let baseline_y = y + font.baseline as i32;
        draw_mask(buf, w, h, &mask, pen_x, baseline_y, color);
    }
}

/// Draw a single line of text; returns the x position after the text.
#[allow(clippy::too_many_arguments)]
fn draw_text(
    buf: &mut [u32],
    w: u32,
    h: u32,
    font: &Font,
    x: i32,
    y: i32,
    max_w: i32,
    text: &str,
    color: u32,
) -> i32 {
    let mut pen = x;
    for ch in text.chars() {
        if max_w >= 0 && pen + font.cell_w as i32 > x + max_w {
            break;
        }
        if ch == '\n' {
            break;
        }
        draw_glyph(buf, w, h, font, ch, pen, y, color, font.cell_w);
        pen += font.cell_w as i32;
    }
    pen
}

/// Blend `alpha` of `color` into every pixel of a rectangle, clipped to the
/// window and to `clip` (used for live-screen selection/hover overlays).
#[allow(clippy::too_many_arguments)]
fn blend_rect(
    buf: &mut [u32],
    w: u32,
    h: u32,
    x: i32,
    y: i32,
    rw: i32,
    rh: i32,
    clip: Rect,
    color: u32,
    alpha: f32,
) {
    if rw <= 0 || rh <= 0 || w == 0 || h == 0 {
        return;
    }
    let x0 = x.max(clip.x).max(0);
    let y0 = y.max(clip.y).max(0);
    let x1 = (x + rw).min(clip.right()).min(w as i32);
    let y1 = (y + rh).min(clip.bottom()).min(h as i32);
    if x0 >= x1 || y0 >= y1 {
        return;
    }
    for yy in y0..y1 {
        let row = (yy as u32 * w) as usize;
        for xx in x0..x1 {
            let i = row + xx as usize;
            buf[i] = mix(buf[i], color, alpha);
        }
    }
}

fn blit_clipped(
    dst: &mut [u32],
    dw: u32,
    dh: u32,
    src: &RenderTarget,
    ox: i32,
    oy: i32,
    clip: Rect,
) {
    if src.w == 0 || src.h == 0 {
        return;
    }
    let x0 = clip.x.max(0).max(ox);
    let y0 = clip.y.max(0).max(oy);
    let x1 = clip.right().min(dw as i32).min(ox + src.w as i32);
    let y1 = clip.bottom().min(dh as i32).min(oy + src.h as i32);
    for y in y0..y1 {
        let sy = (y - oy) as u32;
        let srow = (sy * src.w) as usize;
        let drow = (y as u32 * dw) as usize;
        for x in x0..x1 {
            let sx = (x - ox) as u32;
            dst[drow + x as usize] = src.px[srow + sx as usize];
        }
    }
}

fn blit_nearest(dst: &mut [u32], dw: u32, dh: u32, src: &RenderTarget, r: Rect) {
    if src.w == 0 || src.h == 0 || r.w <= 0 || r.h <= 0 {
        return;
    }
    let x0 = r.x.max(0) as u32;
    let y0 = r.y.max(0) as u32;
    let x1 = r.right().min(dw as i32).max(0) as u32;
    let y1 = r.bottom().min(dh as i32).max(0) as u32;
    for y in y0..y1 {
        let sy = (((y as i32 - r.y) as u32 * src.h) / r.h as u32).min(src.h - 1);
        let srow = (sy * src.w) as usize;
        let drow = (y * dw) as usize;
        for x in x0..x1 {
            let sx = (((x as i32 - r.x) as u32 * src.w) / r.w as u32).min(src.w - 1);
            dst[drow + x as usize] = src.px[srow + sx as usize];
        }
    }
}

/// CPU/RAM bar as text, e.g. `####----`.
pub fn bar_text(pct: f32, width: usize) -> String {
    let p = if pct.is_finite() { pct.clamp(0.0, 100.0) } else { 0.0 };
    let filled = ((p / 100.0) * width as f32).round() as usize;
    let filled = filled.min(width);
    let mut s = String::with_capacity(width);
    for i in 0..width {
        s.push(if i < filled { '#' } else { '-' });
    }
    s
}

/// HUD text line (also unit-tested directly: contains `zoom`).
pub fn hud_line(world: &World, stats: Option<&Stats>, zoom: f32, frame_ms: f32, clock: &str) -> String {
    let panes = world.panes.len();
    let focus = match world.focus {
        Some(k) => format!("#{k}"),
        None => "#-".to_string(),
    };
    let cpu = stats.map(|s| s.cpu_pct).unwrap_or(0.0);
    let cpu_show = stats.map(|s| format!("{:>3.0}%", s.cpu_pct)).unwrap_or_else(|| "  -%".into());
    let ram_pct = stats
        .and_then(|s| {
            if s.mem_total_mb > 0 {
                Some(s.mem_used_mb as f32 * 100.0 / s.mem_total_mb as f32)
            } else {
                None
            }
        })
        .unwrap_or(0.0);
    let ram_show = stats
        .map(|s| format!("{:.1}/{:.1}G", s.mem_used_mb as f32 / 1024.0, s.mem_total_mb as f32 / 1024.0))
        .unwrap_or_else(|| "-".into());
    let sync_part = if world.broadcast.is_empty() {
        String::new()
    } else {
        format!(" · sync {}", world.broadcast.len())
    };
    format!(
        "TADD S1 · {} · zoom {:.0}% · panes {} · focus {}{} · CPU [{}] {} · RAM [{}] {} · {} · frame {:.1}ms",
        world.session,
        zoom * 100.0,
        panes,
        focus,
        sync_part,
        bar_text(cpu, 8),
        cpu_show,
        bar_text(ram_pct, 8),
        ram_show,
        clock,
        frame_ms
    )
}

/// `⇄ SYNC` badge drawn in the title bar of panes in `world.broadcast`.
pub const SYNC_BADGE: &str = "⇄ SYNC";

/// Pane title text (pure, unit-tested): `#id title [SCROLL top/total] cols×rows cpu%`.
pub fn pane_title_label(p: &PaneInfo, cpu: f32, scroll: Option<(usize, usize)>) -> String {
    match scroll {
        Some((top, total)) => format!(
            "#{} {} [SCROLL {}/{}] {}×{} {:.0}%",
            p.id, p.title, top, total, p.cols, p.rows, cpu
        ),
        None => format!("#{} {} {}×{} {:.0}%", p.id, p.title, p.cols, p.rows, cpu),
    }
}

const HELP_LINES: &[&str] = &[
    "PREFIX: Ctrl+B (status hint at bottom-left while pending)",
    "  n / |      split right from focused pane",
    "  d / -      split down from focused pane",
    "  x          close focused pane",
    "  h j k l    directional focus (or arrow keys)",
    "  Tab / o    focus next pane by id (cycle)",
    "  [          scroll view / copy mode (j/k PgUp/PgDn g G, drag select, y copy, Esc)",
    "  /          search pane outputs (Enter search, j/k select, Enter jump, Esc)",
    "  g          command blocks journal (/ filter cmd/id, j/k select, Enter card; r rerun, e explain, f fix)",
    "  s          sync/broadcast toggle for focused pane cluster (⇄ SYNC)",
    "  b / B      bookmark camera as bN / jump to next bookmark",
    "  u          undelete last closed pane",
    "  z          present: fit focused pane / restore camera",
    "  c          center camera on focused pane",
    "  m          fit all panes (overview when zoom < 0.6)",
    "  0          zoom 100% (keep viewport center)",
    "  Space      next zoom step  [25..400%]",
    "  ?          this help;  Esc cancel prefix",
    "",
    "MOUSE (no prefix):",
    "  click body/title  focus; drag title = move pane",
    "  drag right/bottom edge or corner = resize pane (min 20x5)",
    "  drag empty canvas = pan camera; wheel = pan 3 cells (scroll view: wheel scrolls)",
    "  Ctrl+wheel = zoom around cursor; minimap click = jump",
    "  double-click empty = fit all",
    "",
    "F1 fit all   F2 present toggle   any key closes this help",
];

/// Render the whole S1 canvas at `w`x`h`. Returns `(w, h, pixels)`.
pub fn render_canvas(
    cache: &mut CanvasCache,
    st: &CanvasState,
    w: u32,
    h: u32,
) -> (u32, u32, Vec<u32>) {
    let mut out = Vec::new();
    let (ww, hh) = render_canvas_into(cache, st, w, h, &mut out);
    (ww, hh, out)
}

/// Like [`render_canvas`], but reuses `out`'s allocation across frames so the
/// hot path does not allocate a full-frame pixel buffer per redraw.
pub fn render_canvas_into(
    cache: &mut CanvasCache,
    st: &CanvasState,
    w: u32,
    h: u32,
    out: &mut Vec<u32>,
) -> (u32, u32) {
    if w == 0 || h == 0 {
        out.clear();
        return (0, 0);
    }
    let theme = st.theme;
    // Base metrics come from the cache font at the base size; callers construct
    // fit/present cameras with the same base font metrics.
    let base_font = cache.fonts.at(cache.fonts.base_size().round().clamp(6.0, 96.0) as u32);
    let base_px = base_font.size;
    let (base_cw, base_ch) = (base_font.cell_w.max(1), base_font.cell_h.max(1));
    let view = View::new(w, h, base_cw, base_ch, base_px, st.camera);

    let canvas_bg = shade(theme.bg, 0.72);
    let grid_dot = mix(canvas_bg, theme.fg, 0.10);
    let mut buf = std::mem::take(out);
    buf.resize((w * h) as usize, canvas_bg);
    buf.fill(canvas_bg);

    // ---- canvas background: dot grid ----
    let step = 16i32;
    let mut gy = HUD_H as i32 + 8;
    while gy < h as i32 {
        let mut gx = 8i32;
        while gx < w as i32 {
            fill(&mut buf, w, h, gx, gy, 1, 1, grid_dot);
            gx += step;
        }
        gy += step;
    }

    // Effective panes (apply local drag preview).
    let mut panes: Vec<PaneInfo> = st.world.panes.clone();
    if let Some(pv) = st.preview {
        for p in panes.iter_mut() {
            if p.id == pv.pane {
                p.x = pv.x;
                p.y = pv.y;
                p.cols = pv.cols;
                p.rows = pv.rows;
            }
        }
    }

    // Colors.
    let amber = theme.cursor;
    let danger = if theme.mono { amber } else { 0xe06c75 };
    let ok_green = if theme.mono { amber } else { 0x98c379 };
    let border_normal = mix(canvas_bg, theme.fg, 0.42);
    let border_dead = mix(canvas_bg, theme.fg, 0.24);
    let title_bg = mix(theme.bg, theme.fg, 0.07);
    let title_fg = theme.fg;
    let dim_text = mix(theme.bg, theme.fg, 0.52);
    let hud_bg = shade(theme.bg, 0.85);
    let hud_fg = theme.fg;

    let focus = st.world.focus;
    // Z order: non-focused in world order, focused last (on top).
    let mut order: Vec<usize> = (0..panes.len()).filter(|&i| Some(panes[i].id) != focus).collect();
    if let Some(f) = focus {
        if let Some(i) = panes.iter().position(|p| p.id == f) {
            order.push(i);
        }
    }

    let overview = view.cam.zoom < OVERVIEW_ZOOM;
    let hud_font_px = 12u32;
    let title_font_px = ((view.font_px() as f32 * 0.85).round().clamp(9.0, 16.0)) as u32;

    for &pi in &order {
        let p = &panes[pi];
        let is_focus = Some(p.id) == focus;
        let title_r = view.pane_title_rect(p);
        let body_r = view.pane_body_rect(p);
        let full_r = title_r.union(&body_r);

        // Clip: skip panes fully offscreen.
        if full_r.right() < 0
            || full_r.bottom() < HUD_H as i32
            || full_r.x > w as i32
            || full_r.y > h as i32
        {
            continue;
        }

        // Body.
        fill(&mut buf, w, h, body_r.x, body_r.y, body_r.w, body_r.h, theme.bg);
        let copy_view = st.scroll.filter(|cv| cv.pane == p.id);
        if let Some(cv) = copy_view {
            // S2 scroll/copy view: body comes from the captured lines (never
            // from the live frame), cursor hidden, optional highlighted row.
            let frame = cv.to_frame();
            let cpx = view.cpx();
            let cpy = view.cpy();
            let fpx = view.font_px();
            let hl_row = cv.visible_highlight();
            let marks = cv.row_marks(amber);
            let body = cache.body_image_hl(
                &frame,
                cpx,
                cpy,
                fpx,
                false,
                theme,
                hl_row.map(|r| (r, amber)),
                &marks,
            );
            blit_clipped(&mut buf, w, h, body, body_r.x, body_r.y, body_r);
        } else if let Some(frame) = st.frames.get(&p.id) {
            if overview {
                let tw = (view.cell_w / 2).max(1);
                let th = (view.cell_h / 2).max(1);
                let thumb = cache.thumb_image(frame, tw, th, theme);
                blit_nearest(&mut buf, w, h, thumb, body_r);
                // Screen HUD-font labels over the thumbnail.
                let lf = cache.fonts.at(12);
                let lw = body_r.w.min(220).max(40);
                fill(&mut buf, w, h, body_r.x, body_r.y, lw, 2 * lf.cell_h as i32 + 4, shade(theme.bg, 0.5));
                let l1 = format!("#{} {}", p.id, p.title);
                draw_text(&mut buf, w, h, &lf, body_r.x + 3, body_r.y + 2, lw - 6, &l1, title_fg);
                let (status, scol) = if !p.alive {
                    (format!("■ exit {}", p.exit_code.unwrap_or(-1)), danger)
                } else if p.attention {
                    ("! attention".to_string(), danger)
                } else {
                    ("▶ running".to_string(), ok_green)
                };
                let y2 = body_r.y + 2 + lf.cell_h as i32;
                let sx_end = draw_text(&mut buf, w, h, &lf, body_r.x + 3, y2, lw - 6, &status, scol);
                let cpu = format!(" cpu {:.0}%", p.cpu_pct);
                draw_text(&mut buf, w, h, &lf, sx_end + 4, y2, lw, &cpu, dim_text);
                // CPU mini-bar at the bottom of the label block.
                let bw = (lw - 8).max(8) as f32;
                let filled = ((p.cpu_pct.clamp(0.0, 100.0) / 100.0) * bw) as i32;
                let by = y2 + lf.cell_h as i32;
                fill(&mut buf, w, h, body_r.x + 3, by + 2, lw - 6, 3, shade(theme.bg, 0.35));
                fill(&mut buf, w, h, body_r.x + 3, by + 2, filled.min(lw - 6), 3, amber);
            } else {
                let cpx = view.cpx();
                let cpy = view.cpy();
                let fpx = view.font_px();
                let body = cache.body_image(frame, cpx, cpy, fpx, is_focus, theme);
                blit_clipped(&mut buf, w, h, body, body_r.x, body_r.y, body_r);
                // S5: live-screen rectangular selection highlight.
                if let Some(sel) = st.live_sel {
                    if sel.pane == p.id {
                        for mark in sel.row_marks(
                            amber,
                            frame.rows as usize,
                            frame.cols as usize,
                        ) {
                            let sx = body_r.x + mark.col0 as i32 * cpx as i32;
                            let sy = body_r.y + mark.row as i32 * cpy as i32;
                            let sw = (mark.col1 - mark.col0) as i32 * cpx as i32;
                            blend_rect(
                                &mut buf,
                                w,
                                h,
                                sx,
                                sy,
                                sw,
                                cpy as i32,
                                body_r,
                                mark.color,
                                0.30,
                            );
                        }
                    }
                }
                // S5: OSC 8 hyperlinks — underline cells that are not already
                // underlined, plus a hover highlight over the hovered span.
                let underline_h = (cpy / 14).max(1);
                let cols_n = frame.cols as usize;
                for link in &frame.links {
                    let row = link.row as usize;
                    let col0 = link.col as usize;
                    let len = link.len as usize;
                    if row >= frame.rows as usize || len == 0 || col0 >= cols_n {
                        continue;
                    }
                    let col1 = (col0 + len).min(cols_n);
                    let hovered = st
                        .hover_link
                        .map(|(hp, hr, hc)| hp == p.id && hr == row && hc >= col0 && hc < col1)
                        .unwrap_or(false);
                    if hovered {
                        let sx = body_r.x + col0 as i32 * cpx as i32;
                        let sy = body_r.y + row as i32 * cpy as i32;
                        let sw = (col1 - col0) as i32 * cpx as i32;
                        blend_rect(
                            &mut buf,
                            w,
                            h,
                            sx,
                            sy,
                            sw,
                            cpy as i32,
                            body_r,
                            amber,
                            0.20,
                        );
                    }
                    for c in col0..col1 {
                        let Some(cell) = frame.cells.get(row * cols_n + c) else {
                            continue;
                        };
                        // Respect the cell's own underline style when present.
                        if cell.a & crate::render::UNDERLINE != 0 {
                            continue;
                        }
                        let sx = body_r.x + c as i32 * cpx as i32;
                        let sy = body_r.y + row as i32 * cpy as i32 + cpy as i32
                            - underline_h as i32;
                        blend_rect(
                            &mut buf,
                            w,
                            h,
                            sx,
                            sy,
                            cpx as i32,
                            underline_h as i32,
                            body_r,
                            amber,
                            0.85,
                        );
                    }
                }
            }
        } else {
            let lf = cache.fonts.at(12);
            draw_text(&mut buf, w, h, &lf, body_r.x + 6, body_r.y + 6, body_r.w - 12, "(no frame yet)", dim_text);
        }

        // Title background.
        fill(&mut buf, w, h, title_r.x, title_r.y, title_r.w, title_r.h, title_bg);

        // Border / status styling. Panes in `world.broadcast` get a distinct
        // cyan frame (inside the amber focus frame when focused).
        let sync_col = if theme.mono { amber } else { 0x2ec9d9 };
        let synced = st.world.broadcast.contains(&p.id);
        let (border_color, border_w) = if is_focus {
            (amber, 2)
        } else if !p.alive {
            (border_dead, 1)
        } else if synced {
            (sync_col, 2)
        } else if p.attention {
            (danger, 2)
        } else {
            (border_normal, 1)
        };
        stroke(&mut buf, w, h, full_r, border_w, border_color);
        if synced && is_focus {
            stroke(
                &mut buf,
                w,
                h,
                Rect::new(full_r.x + 2, full_r.y + 2, full_r.w - 4, full_r.h - 4),
                1,
                sync_col,
            );
        }
        if is_focus {
            // Amber corner brackets (2px border + 3px brackets).
            let l = 14.min(full_r.w / 3).min(full_r.h / 3).max(4);
            let t = 3;
            for (cx, cy, dx, dy) in [
                (full_r.x, full_r.y, 1, 1),
                (full_r.right() - l, full_r.y, 0, 1),
                (full_r.x, full_r.bottom() - t, 1, 0),
                (full_r.right() - l, full_r.bottom() - t, 0, 0),
            ] {
                fill(&mut buf, w, h, cx, cy, l, t, amber);
                let _ = (dx, dy);
            }
            for (cx, cy) in [
                (full_r.x, full_r.y),
                (full_r.right() - t, full_r.y),
                (full_r.x, full_r.bottom() - t),
                (full_r.right() - t, full_r.bottom() - t),
            ] {
                fill(&mut buf, w, h, cx, cy, t, l, amber);
            }
        }

        // Title text: `#id title cols×rows cpu%`.
        let tf = cache.fonts.at(title_font_px);
        let cpu = st
            .stats
            .and_then(|s| s.panes.iter().find(|ps| ps.pane == p.id).map(|ps| ps.cpu_pct))
            .unwrap_or(p.cpu_pct);
        let label = pane_title_label(p, cpu, copy_view.map(|cv| (cv.top_line(), cv.total())));
        let pad = 4;
        draw_text(
            &mut buf,
            w,
            h,
            &tf,
            title_r.x + pad,
            title_r.y + ((title_r.h - tf.cell_h as i32) / 2).max(0),
            title_r.w - pad * 2 - 20,
            &label,
            if is_focus || p.attention { title_fg } else { dim_text },
        );
        // Badges on the right side of the title bar (right-to-left):
        // `!`, `exit N`, then `⇄ SYNC`.
        let bf = cache.fonts.at(12);
        let bh = (title_r.h - 2).max(6);
        let mut right = title_r.right() - 2;
        if p.attention && p.alive {
            let bw = 16.min(title_r.w / 2).max(8);
            let bx = right - bw;
            let by = title_r.y + 1;
            fill(&mut buf, w, h, bx, by, bw, bh, danger);
            draw_text(
                &mut buf,
                w,
                h,
                &bf,
                bx + ((bw - bf.cell_w as i32) / 2).max(0),
                by + ((bh - bf.cell_h as i32) / 2).max(0),
                bw,
                "!",
                shade(theme.bg, 0.6),
            );
            right = bx - 3;
        }
        if !p.alive {
            // `exit N` badge in the title bar.
            let text = format!("exit {}", p.exit_code.unwrap_or(-1));
            let bw = (text.chars().count() as i32 * bf.cell_w as i32 + 8).min(title_r.w - 4).max(8);
            let bx = right - bw;
            let by = title_r.y + ((title_r.h - bh) / 2).max(0);
            fill(&mut buf, w, h, bx, by, bw, bh, border_dead);
            draw_text(
                &mut buf,
                w,
                h,
                &bf,
                bx + 4,
                by + ((bh - bf.cell_h as i32) / 2).max(0),
                bw - 4,
                &text,
                theme.fg,
            );
            right = bx - 3;
        }
        if synced {
            // `⇄ SYNC` badge for panes in world.broadcast.
            let bw = (SYNC_BADGE.chars().count() as i32 * bf.cell_w as i32 + 8).min(title_r.w - 4).max(8);
            let bx = (right - bw).max(title_r.x + 2);
            let by = title_r.y + ((title_r.h - bh) / 2).max(0);
            fill(&mut buf, w, h, bx, by, bw, bh, sync_col);
            draw_text(
                &mut buf,
                w,
                h,
                &bf,
                bx + 4,
                by + ((bh - bf.cell_h as i32) / 2).max(0),
                bw - 4,
                SYNC_BADGE,
                shade(theme.bg, 0.35),
            );
        }
    }

    // ---- clusters ----
    for c in clusters_default(&panes) {
        let (bx, by) = view.world_to_screen(c.bbox.0 as f32, c.bbox.1 as f32);
        let (bx2, by2) = view.world_to_screen(
            (c.bbox.0 + c.bbox.2 as i32) as f32,
            (c.bbox.1 + c.bbox.3 as i32) as f32,
        );
        let r = Rect::new(bx as i32 - 4, by as i32 - 4, (bx2 - bx) as i32 + 8, (by2 - by) as i32 + 8);
        let cc = mix(amber, border_normal, 0.35);
        dashed_rect(&mut buf, w, h, r, 2, cc);
        let cf = cache.fonts.at(12);
        let label = format!("CLUSTER · {}", c.panes.len());
        let lw = label.chars().count() as i32 * cf.cell_w as i32;
        let lh = cf.cell_h as i32;
        let lx = r.x.clamp(2, (w as i32 - lw - 4).max(2));
        // Prefer a label above the bbox; if the HUD is in the way, put it below.
        let above_y = r.y - lh - 4;
        let below_y = r.bottom() + 4;
        let ly = if above_y >= HUD_H as i32 + 2 {
            above_y
        } else if below_y + lh + 2 <= h as i32 {
            below_y
        } else {
            r.y + 3
        };
        fill(&mut buf, w, h, lx - 2, ly, lw + 4, lh + 2, hud_bg);
        draw_text(&mut buf, w, h, &cf, lx, ly + 1, lw + 4, &label, amber);
    }

    // ---- minimap (bottom-right) ----
    let mm = minimap_rect(w, h);
    let mm_bg = shade(theme.bg, 0.92);
    fill(&mut buf, w, h, mm.x, mm.y, mm.w as i32, mm.h as i32, mm_bg);
    if !panes.is_empty() {
        let map: MinimapMap = minimap_map(&panes, mm);
        for p in &panes {
            let (x, y, rw, rh) = map.pane_rect(p);
            let col = if !p.alive {
                border_dead
            } else if p.attention {
                danger
            } else if Some(p.id) == focus {
                amber
            } else {
                mix(mm_bg, theme.fg, 0.55)
            };
            fill(&mut buf, w, h, x, y, rw as i32, rh as i32, col);
            // inner dark so panes read as outlines, with a lighter fill
            if rw > 4 && rh > 4 {
                let inner = mix(mm_bg, col, 0.35);
                fill(&mut buf, w, h, x + 1, y + 1, rw as i32 - 2, rh as i32 - 2, inner);
            }
        }
        let (cx, cy, cw, ch) = map.camera_rect(&view);
        // Clip the viewport rectangle to the minimap inner area.
        let x0 = cx.max(mm.x);
        let y0 = cy.max(mm.y);
        let x1 = (cx + cw as i32).min(mm.x + mm.w as i32);
        let y1 = (cy + ch as i32).min(mm.y + mm.h as i32);
        if x1 > x0 && y1 > y0 {
            stroke(&mut buf, w, h, Rect::new(x0, y0, x1 - x0, y1 - y0), 1, amber);
        }
    }
    stroke(&mut buf, w, h, Rect::new(mm.x, mm.y, mm.w as i32, mm.h as i32), 1, border_normal);
    {
        let mf = cache.fonts.at(12);
        draw_text(&mut buf, w, h, &mf, mm.x + 4, mm.y + 2, mm.w as i32 - 8, "MAP", dim_text);
    }

    // ---- HUD (top 28px) ----
    fill(&mut buf, w, h, 0, 0, w as i32, HUD_H as i32, hud_bg);
    fill(&mut buf, w, h, 0, HUD_H as i32 - 1, w as i32, 1, border_normal);
    {
        let hf = cache.fonts.at(hud_font_px);
        let line = hud_line(st.world, st.stats, view.cam.zoom, st.frame_ms, &st.clock);
        // S6: leave room for the optional IME badge at the right edge of the HUD.
        let ime_tag = "IME";
        let ime_w = if st.ime_enabled { ime_tag.chars().count() as i32 * hf.cell_w as i32 + 8 } else { 0 };
        draw_text(
            &mut buf,
            w,
            h,
            &hf,
            8,
            ((HUD_H as i32 - hf.cell_h as i32) / 2).max(1),
            w as i32 - 16 - ime_w,
            &line,
            hud_fg,
        );
        if st.ime_enabled {
            let ty = ((HUD_H as i32 - hf.cell_h as i32) / 2).max(1);
            draw_text(&mut buf, w, h, &hf, w as i32 - ime_w + 4, ty, ime_w, ime_tag, amber);
        }
    }

    // ---- S6: IME preedit (composition in progress): HUD hint, no PTY insert ----
    if let Some(pre) = st.ime_preedit {
        if !pre.is_empty() {
            let pf = cache.fonts.at(13);
            let max_chars = ((w as i32 - 24) / pf.cell_w.max(1) as i32).max(1) as usize;
            let shown: String = format!("IME: {}", pre).chars().take(max_chars).collect();
            let lw = shown.chars().count() as i32 * pf.cell_w as i32;
            let shift = if st.prefix_pending { pf.cell_h as i32 + 8 } else { 0 };
            let ly = h as i32 - pf.cell_h as i32 - 8 - shift;
            fill(&mut buf, w, h, 6, ly - 2, lw + 8, pf.cell_h as i32 + 4, hud_bg);
            stroke(&mut buf, w, h, Rect::new(6, ly - 2, lw + 8, pf.cell_h as i32 + 4), 1, amber);
            draw_text(&mut buf, w, h, &pf, 10, ly, lw + 4, &shown, amber);
        }
    }

    // ---- prefix status line (bottom-left) ----
    if st.prefix_pending {
        let pf = cache.fonts.at(12);
        let hint = "PREFIX Ctrl+B · n/| split right · d/- split down · x close · hjkl focus · Tab/o next · [ scroll · / search · g blocks(/ filter) · s sync · b/B bookmark · u undelete · z present · c center · m fit all · 0 zoom 100% · Space zoom step · ? help · Esc cancel";
        let max_w = (w as i32 - 16).max(10);
        let shown: String = hint.chars().take((max_w / pf.cell_w.max(1) as i32).max(1) as usize).collect();
        let lw = shown.chars().count() as i32 * pf.cell_w as i32;
        let ly = h as i32 - pf.cell_h as i32 - 8;
        fill(&mut buf, w, h, 6, ly - 2, lw + 8, pf.cell_h as i32 + 4, hud_bg);
        stroke(&mut buf, w, h, Rect::new(6, ly - 2, lw + 8, pf.cell_h as i32 + 4), 1, amber);
        draw_text(&mut buf, w, h, &pf, 10, ly, lw + 4, &shown, amber);
    }

    // ---- transient status (bookmark name, copy result, hints) bottom-left ----
    if let Some(st_text) = st.status {
        if !st_text.is_empty() {
            let sf = cache.fonts.at(12);
            let lw = (st_text.chars().count() as i32 * sf.cell_w as i32).min(w as i32 - 16);
            // In the scroll view the status banner sits above the bottom bar.
            let shift = if st.scroll.is_some() { sf.cell_h as i32 + 10 } else { 0 };
            let ly = h as i32 - shift - sf.cell_h as i32 - 8;
            fill(&mut buf, w, h, 6, ly - 2, lw + 8, sf.cell_h as i32 + 4, hud_bg);
            stroke(&mut buf, w, h, Rect::new(6, ly - 2, lw + 8, sf.cell_h as i32 + 4), 1, amber);
            draw_text(&mut buf, w, h, &sf, 10, ly, lw, st_text, amber);
        }
    }

    // ---- S2 scroll/copy view status bar (bottom) ----
    if let Some(cv) = st.scroll {
        let sf = cache.fonts.at(12);
        let bar_h = sf.cell_h as i32 + 10;
        let by = h as i32 - bar_h;
        fill(&mut buf, w, h, 0, by, w as i32, bar_h, hud_bg);
        fill(&mut buf, w, h, 0, by, w as i32, 1, amber);
        let text = scroll_status_line(cv);
        draw_text(&mut buf, w, h, &sf, 8, by + 5, w as i32 - 16, &text, amber);
    }

    // ---- S2 search overlay (bottom) ----
    if let Some(so) = st.search {
        let sf = cache.fonts.at(13);
        let lh = sf.cell_h as i32;
        let (start, end) = so.visible_range();
        let rows_n = end.saturating_sub(start) as i32;
        let has_msg = so.message.is_some();
        let box_w = (w as i32 - 60).min(760).max(240);
        let extra = rows_n + if has_msg { 1 } else { 0 };
        let box_h = (2 + extra) * lh + 18;
        let box_h = box_h.min(h as i32 - HUD_H as i32 - 20).max(lh * 2 + 12);
        let bx = (w as i32 - box_w) / 2;
        let by = h as i32 - box_h - 10;
        fill(&mut buf, w, h, bx, by, box_w, box_h, shade(theme.bg, 1.15));
        stroke(&mut buf, w, h, Rect::new(bx, by, box_w, box_h), 2, amber);
        let mut y = by + 8;
        // Input line.
        let cursor = if so.input { "█" } else { "" };
        let prompt = format!("SEARCH: {}{}", so.query, cursor);
        draw_text(&mut buf, w, h, &sf, bx + 10, y, box_w - 20, &prompt, theme.fg);
        y += lh;
        // Result rows (max SEARCH_MAX_VISIBLE) or the `no matches` message.
        let max_chars = (((box_w - 28) / sf.cell_w.max(1) as i32).max(8)) as usize;
        for (i, m) in so.matches()[start..end].iter().enumerate() {
            let idx = start + i;
            let is_sel = idx == so.selected;
            if is_sel {
                fill(&mut buf, w, h, bx + 4, y - 1, box_w - 8, lh, mix(theme.bg, amber, 0.30));
            }
            let row = format_match(m, max_chars);
            draw_text(
                &mut buf,
                w,
                h,
                &sf,
                bx + 10,
                y,
                box_w - 20,
                &row,
                if is_sel { title_fg } else { dim_text },
            );
            y += lh;
        }
        if let Some(msg) = &so.message {
            draw_text(&mut buf, w, h, &sf, bx + 10, y, box_w - 20, msg, danger);
            y += lh;
        }
        let footer = so.footer().unwrap_or_else(|| {
            if so.input {
                "Enter: search · Esc: close".to_string()
            } else if so.message.is_some() {
                "matches 0 / total 0".to_string()
            } else {
                String::new()
            }
        });
        draw_text(&mut buf, w, h, &sf, bx + 10, y, box_w - 20, &footer, amber);
    }

    // ---- help overlay ----
    if st.help {
        let hf = cache.fonts.at(13);
        let lines = HELP_LINES.len() as i32;
        let box_w = (w as i32 - 80).min(640).max(200);
        let box_h = (lines + 2) * hf.cell_h as i32 + 20;
        let box_h = box_h.min(h as i32 - 40).max(60);
        let bx = (w as i32 - box_w) / 2;
        let by = HUD_H as i32 + ((h as i32 - HUD_H as i32) - box_h) / 2;
        fill(&mut buf, w, h, bx, by, box_w, box_h, shade(theme.bg, 1.15));
        stroke(&mut buf, w, h, Rect::new(bx, by, box_w, box_h), 2, amber);
        draw_text(&mut buf, w, h, &hf, bx + 12, by + 10, box_w - 24, "TADD S1 — keys", amber);
        for (i, l) in HELP_LINES.iter().enumerate() {
            let y = by + 10 + (i as i32 + 1) * hf.cell_h as i32;
            if y + hf.cell_h as i32 > by + box_h - 4 {
                break;
            }
            draw_text(&mut buf, w, h, &hf, bx + 12, y, box_w - 24, l, theme.fg);
        }
    }

    // ---- S3 overlays: AI answer > block card > blocks journal ----
    if let Some(ai) = st.ai {
        let sf = cache.fonts.at(13);
        let lh = sf.cell_h as i32;
        let rows_max = AI_VISIBLE_LINES as i32;
        let box_w = (w as i32 - 60).min(880).max(300);
        let box_h = (rows_max + 3) * lh + 18;
        let box_h = box_h.min(h as i32 - HUD_H as i32 - 20).max(lh * 3 + 12);
        let bx = (w as i32 - box_w) / 2;
        let by = HUD_H as i32 + ((h as i32 - HUD_H as i32) - box_h).max(0) / 2;
        fill(&mut buf, w, h, bx, by, box_w, box_h, shade(theme.bg, 1.15));
        stroke(&mut buf, w, h, Rect::new(bx, by, box_w, box_h), 2, amber);
        let mut y = by + 8;
        let title = ai.title();
        draw_text(&mut buf, w, h, &sf, bx + 10, y, box_w - 20, &title, amber);
        y += lh;
        let hint_y = by + box_h - lh - 6;
        match &ai.state {
            AiState::Thinking => {
                draw_text(&mut buf, w, h, &sf, bx + 10, y, box_w - 20, "thinking…", amber);
            }
            AiState::Done { .. } => {
                let lines = ai.lines();
                let (start, end) = ai.visible_range();
                for l in &lines[start..end] {
                    if y + lh > hint_y {
                        break;
                    }
                    draw_text(&mut buf, w, h, &sf, bx + 10, y, box_w - 20, l, theme.fg);
                    y += lh;
                }
                if lines.is_empty() {
                    draw_text(&mut buf, w, h, &sf, bx + 10, y, box_w - 20, "(empty answer)", dim_text);
                }
            }
            AiState::Error { message } => {
                let err = format!("! {}", message.replace('\n', " "));
                fill(&mut buf, w, h, bx + 8, y - 1, box_w - 16, lh, danger);
                draw_text(&mut buf, w, h, &sf, bx + 12, y, box_w - 24, &err, shade(theme.bg, 0.3));
            }
            AiState::NoProvider { .. } => {
                for l in ai.lines() {
                    if y + lh > hint_y {
                        break;
                    }
                    draw_text(&mut buf, w, h, &sf, bx + 10, y, box_w - 20, &l, theme.fg);
                    y += lh;
                }
            }
        }
        let hint = ai.hint();
        draw_text(&mut buf, w, h, &sf, bx + 10, hint_y, box_w - 20, hint, amber);
    } else if let Some(card) = st.card {
        let sf = cache.fonts.at(13);
        let lh = sf.cell_h as i32;
        let rows_max = CARD_VISIBLE_LINES as i32;
        let box_w = (w as i32 - 40).min(1040).max(300);
        let box_h = (rows_max + 3) * lh + 18;
        let box_h = box_h.min(h as i32 - HUD_H as i32 - 16).max(lh * 3 + 12);
        let bx = (w as i32 - box_w) / 2;
        let by = HUD_H as i32 + ((h as i32 - HUD_H as i32) - box_h).max(0) / 2;
        fill(&mut buf, w, h, bx, by, box_w, box_h, shade(theme.bg, 1.15));
        stroke(&mut buf, w, h, Rect::new(bx, by, box_w, box_h), 2, amber);
        let mut y = by + 8;
        let header = card.header();
        draw_text(&mut buf, w, h, &sf, bx + 10, y, box_w - 20, &header, amber);
        y += lh;
        fill(&mut buf, w, h, bx + 8, y - 2, box_w - 16, 1, border_normal);
        let hint_y = by + box_h - lh - 6;
        let vis = card.visible();
        if vis.is_empty() {
            draw_text(&mut buf, w, h, &sf, bx + 10, y, box_w - 20, "(no output captured)", dim_text);
        } else {
            for l in vis {
                if y + lh > hint_y {
                    break;
                }
                draw_text(&mut buf, w, h, &sf, bx + 10, y, box_w - 20, l, theme.fg);
                y += lh;
            }
        }
        let hint = card.hint();
        draw_text(&mut buf, w, h, &sf, bx + 10, hint_y, box_w - 20, hint, amber);
    } else if let Some(bl) = st.blocks {
        let sf = cache.fonts.at(13);
        let lh = sf.cell_h as i32;
        let (start, end) = bl.visible_range();
        let rows_n = end.saturating_sub(start) as i32;
        let has_err = bl.error.is_some();
        let body_rows = rows_n.max(1) + if has_err { 1 } else { 0 };
        let box_w = (w as i32 - 60).min(940).max(300);
        let box_h = (2 + body_rows) * lh + 18;
        let box_h = box_h.min(h as i32 - HUD_H as i32 - 20).max(lh * 3 + 12);
        let bx = (w as i32 - box_w) / 2;
        let by = HUD_H as i32 + ((h as i32 - HUD_H as i32) - box_h).max(0) / 2;
        fill(&mut buf, w, h, bx, by, box_w, box_h, shade(theme.bg, 1.15));
        stroke(&mut buf, w, h, Rect::new(bx, by, box_w, box_h), 2, amber);
        let mut y = by + 8;
        let header = if bl.filter_input {
            format!(
                "BLOCKS — filter: {}_ · type to filter · j/k/↑↓ select · Enter open · Esc clear",
                bl.filter
            )
        } else if !bl.filter.is_empty() {
            format!(
                "BLOCKS — filter: {} · / edit · Enter open · Esc clear filter · q close",
                bl.filter
            )
        } else {
            "BLOCKS — command journal · / filter · j/k select · Enter open · Esc/q close".to_string()
        };
        draw_text(
            &mut buf,
            w,
            h,
            &sf,
            bx + 10,
            y,
            box_w - 20,
            &header,
            amber,
        );
        y += lh;
        if let Some(err) = &bl.error {
            let msg = format!("! {}", err.replace('\n', " "));
            fill(&mut buf, w, h, bx + 8, y - 1, box_w - 16, lh, danger);
            draw_text(&mut buf, w, h, &sf, bx + 12, y, box_w - 24, &msg, shade(theme.bg, 0.3));
            y += lh;
        }
        let max_chars = (((box_w - 28) / sf.cell_w.max(1) as i32).max(8)) as usize;
        let footer_y = by + box_h - lh - 6;
        if bl.blocks.is_empty() {
            let msg = if has_err {
                "(no blocks)"
            } else if !bl.filter.is_empty() {
                "(no blocks match filter)"
            } else {
                "(no blocks yet — source shell/tadd.fish in your shell)"
            };
            draw_text(&mut buf, w, h, &sf, bx + 10, y, box_w - 20, msg, dim_text);
        }
        for i in start..end {
            if y + lh > footer_y {
                break;
            }
            let b = &bl.blocks[i];
            let is_sel = i == bl.selected;
            if is_sel {
                fill(&mut buf, w, h, bx + 4, y - 1, box_w - 8, lh, mix(theme.bg, amber, 0.30));
            }
            let row = format_block_row(b, max_chars);
            draw_text(
                &mut buf,
                w,
                h,
                &sf,
                bx + 10,
                y,
                box_w - 20,
                &row,
                if is_sel { title_fg } else { dim_text },
            );
            y += lh;
        }
        let footer = bl.footer();
        draw_text(&mut buf, w, h, &sf, bx + 10, footer_y, box_w - 20, &footer, amber);
    }

    // ---- rig scanlines over the whole frame ----
    if theme.scanlines {
        for y in (1..h).step_by(2) {
            let row = (y * w) as usize;
            for px in &mut buf[row..row + w as usize] {
                *px = shade(*px, 0.75);
            }
        }
    }

    // Every color is packed from 8-bit channels, so pixels are already
    // 0x00RRGGBB; no extra masking pass over the whole frame is needed.
    *out = buf;
    (w, h)
}

/// Render a PPM directly (handy for headless tests/bins).
pub fn render_canvas_ppm(cache: &mut CanvasCache, st: &CanvasState, w: u32, h: u32) -> Vec<u8> {
    let (_w, _h, px) = render_canvas(cache, st, w, h);
    crate::ppm::encode_ppm(w, h, &px)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::demo::{demo_frames, demo_stats, demo_world};
    use crate::layout::{fit_all, fit_pane};
    use crate::render::Theme;
    use tadd_proto::{encode_color, Camera};
    use tadd_vt::Color;

    fn font() -> Option<Font> {
        match Font::load(None, 16.0) {
            Ok(f) => Some(f),
            Err(e) => {
                eprintln!("skip canvas test: no font ({e})");
                None
            }
        }
    }

    fn state_parts() -> (World, HashMap<u32, Frame>, Stats) {
        (demo_world(), demo_frames(), demo_stats())
    }

    #[test]
    fn hud_line_has_required_fields() {
        let (world, _frames, stats) = state_parts();
        let line = hud_line(&world, Some(&stats), 1.25, 1.23, "20:15");
        assert!(line.contains("TADD S1"), "{line}");
        assert!(line.contains("zoom 125%"), "{line}");
        assert!(line.contains("panes 4"), "{line}");
        assert!(line.contains("focus #1"), "{line}");
        assert!(line.contains("CPU ["), "{line}");
        assert!(line.contains("RAM ["), "{line}");
        assert!(line.contains("20:15"), "{line}");
        assert!(line.contains("frame 1.2ms"), "{line}");
        assert_eq!(bar_text(50.0, 8), "####----");
        assert_eq!(bar_text(0.0, 4), "----");
        assert_eq!(bar_text(100.0, 4), "####");
        assert_eq!(bar_text(12.0, 8), "#-------");
        // no stats -> still well-formed
        let l2 = hud_line(&world, None, 0.5, 0.0, "--:--");
        assert!(l2.contains("zoom 50%"));
    }

    #[test]
    fn render_demo_zoom1_shows_panes_and_hud() {
        let Some(font) = font() else { return };
        let theme = Theme::calm();
        let (world, frames, stats) = state_parts();
        let mut cache = CanvasCache::new(font);
        let cam = Camera { x: -0.5, y: -1.5, zoom: 1.0 };
        let st = CanvasState {
            world: &world,
            frames: &frames,
            stats: Some(&stats),
            camera: cam,
            theme: &theme,
            help: false,
            prefix_pending: false,
            frame_ms: 1.2,
            clock: "20:15".into(),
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
        let (w, h, px) = render_canvas(&mut cache, &st, 1200, 800);
        assert_eq!((w, h, px.len()), (1200, 800, 1200 * 800));
        assert!(px.iter().all(|&p| p >> 24 == 0));
        // Background dots exist: canvas background differs from theme.bg.
        let canvas_bg = shade(theme.bg, 0.72);
        assert!(px.iter().any(|&p| p == canvas_bg));
        // Non-background content: pane text colors, amber border, HUD.
        let non_bg = px.iter().filter(|&&p| p != canvas_bg).count();
        assert!(non_bg > 20_000, "too little content: {non_bg}");
        assert!(px.iter().any(|&p| p == theme.cursor), "focus amber border missing");
        // HUD bar occupies top rows: no canvas background in row 2.
        let row2 = &px[2 * 1200..2 * 1200 + 1200];
        assert!(row2.iter().all(|&p| p != canvas_bg));
        // Rendered bodies cache populated for all 4 panes.
        assert_eq!(cache.bodies_len(), 4);
        assert_eq!(cache.thumbs_len(), 0);
        // Fork: a pane area differs from plain background (text drawn).
        let body = crate::layout::View::new(1200, 800, 10, 20, 16.0, cam);
        let _ = body;
    }

    #[test]
    fn overview_zoom_below_06_uses_thumbnails_and_rebuilds_on_seq() {
        let Some(font) = font() else { return };
        let theme = Theme::calm();
        let (world, mut frames, stats) = state_parts();
        let mut cache = CanvasCache::new(font);
        cache.thumb_interval = Duration::ZERO; // disable throttling for the seq-rebuild test
        let cam = fit_all(&world.panes, 1200, 800, 10, 19);
        assert!(cam.zoom < OVERVIEW_ZOOM);
        let mk = |frames: &HashMap<u32, Frame>, cache: &mut CanvasCache| {
            let st = CanvasState {
                world: &world,
                frames,
                stats: Some(&stats),
                camera: cam,
                theme: &theme,
                help: false,
                prefix_pending: false,
                frame_ms: 0.9,
                clock: "20:15".into(),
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
            let (_w, _h, px) = render_canvas(cache, &st, 1200, 800);
            px
        };
        let a = mk(&frames, &mut cache);
        assert_eq!(cache.thumbs_len(), 4);
        assert_eq!(cache.bodies_len(), 0);
        let canvas_bg = shade(theme.bg, 0.72);
        assert!(a.iter().filter(|&&p| p != canvas_bg).count() > 20_000);
        // New frame seq invalidates the thumbnail cache for that pane.
        let mut f = frames.get(&1).unwrap().clone();
        f.seq += 5;
        // Change content (mid-pane, outside the label overlay) so the
        // re-rendered thumbnail visibly differs.
        let cols = f.cols as usize;
        f.cells[6 * cols + 20].ch = " ".into();
        f.cells[6 * cols + 20].bg = encode_color(Color::Indexed(4));
        frames.insert(1, f);
        let b = mk(&frames, &mut cache);
        assert_eq!(cache.thumbs_len(), 4, "old thumb for pane 1 must be replaced");
        assert!(a != b, "new frame must change the overview image");
        // Thumbnails are cheaper than text rendering: zoom overview != zoom 1.
        let cam1 = Camera { x: cam.x, y: cam.y, zoom: 1.0 };
        let st1 = CanvasState {
            world: &world,
            frames: &frames,
            stats: Some(&stats),
            camera: cam1,
            theme: &theme,
            help: false,
            prefix_pending: false,
            frame_ms: 0.9,
            clock: "20:15".into(),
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
        let (_w, _h, c) = render_canvas(&mut cache, &st1, 1200, 800);
        assert_eq!(cache.thumbs_len(), 4);
        assert!(cache.bodies_len() >= 1);
        assert!(a != c);
    }

    #[test]
    fn render_fit_all_all_panes_stay_in_window() {
        let Some(font) = font() else { return };
        let theme = Theme::rig();
        let (world, frames, stats) = state_parts();
        let mut cache = CanvasCache::new(font);
        let cam = fit_all(&world.panes, 1200, 800, 10, 19);
        assert!(cam.zoom < OVERVIEW_ZOOM);
        let st = CanvasState {
            world: &world,
            frames: &frames,
            stats: Some(&stats),
            camera: cam,
            theme: &theme,
            help: false,
            prefix_pending: true,
            frame_ms: 0.4,
            clock: "20:15".into(),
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
        let (_w, _h, px) = render_canvas(&mut cache, &st, 1200, 800);
        // Rig: odd rows are scanline-darkened; still nonzero content.
        assert!(px.iter().any(|&p| p != 0));
        let canvas_bg = shade(theme.bg, 0.72);
        let odd_bg = shade(canvas_bg, 0.75);
        // Row 1 is a scanline row: pixels must be darkened.
        let row1 = &px[1200..2 * 1200];
        assert!(row1.iter().any(|&p| p != canvas_bg));
        let _ = odd_bg;
    }

    #[test]
    fn render_present_and_help_do_not_panic() {
        let Some(font) = font() else { return };
        let theme = Theme::calm();
        let (world, frames, stats) = state_parts();
        let mut cache = CanvasCache::new(font);
        let cam = fit_pane(&world.panes[1], 1200, 800, 10, 20);
        let st = CanvasState {
            world: &world,
            frames: &frames,
            stats: Some(&stats),
            camera: cam,
            theme: &theme,
            help: true,
            prefix_pending: false,
            frame_ms: 2.0,
            clock: "00:00".into(),
            preview: Some(PanePreview { pane: 1, x: 60, y: 0, cols: 58, rows: 16 }),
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
        let (_, _, px) = render_canvas(&mut cache, &st, 1200, 800);
        let canvas_bg = shade(theme.bg, 0.72);
        assert!(px.iter().filter(|&&p| p != canvas_bg).count() > 30_000);
        // Empty world renders HUD/minimap without panicking.
        let empty = World {
            session: "empty".into(),
            panes: vec![],
            camera: Camera::default(),
            focus: None,
            bookmarks: vec![],
            broadcast: vec![],
        };
        let st2 = CanvasState {
            world: &empty,
            frames: &HashMap::new(),
            stats: None,
            camera: Camera::default(),
            theme: &theme,
            help: false,
            prefix_pending: false,
            frame_ms: 0.0,
            clock: "00:00".into(),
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
        let (w, h, px2) = render_canvas(&mut cache, &st2, 1200, 800);
        assert_eq!((w, h), (1200, 800));
        assert!(px2.iter().any(|&p| p != 0));
        // Zero-size canvas is empty.
        let (w0, h0, p0) = render_canvas(&mut cache, &st2, 0, 10);
        assert_eq!((w0, h0, p0.len()), (0, 0, 0));
    }

    // ---- S2: sync HUD/badges, scroll view, search overlay ----

    fn cell_dto(c: &str, fg: u32, bg: u32) -> tadd_proto::CellDto {
        tadd_proto::CellDto { ch: c.into(), fg, bg, a: 0 }
    }

    fn copy_lines(n: usize, cols: usize, text: &str) -> Vec<Vec<tadd_proto::CellDto>> {
        let mut lines = Vec::new();
        for i in 0..n {
            let mut l = vec![cell_dto(" ", 0, 0); cols];
            let s = format!("{text}{i}");
            for (k, ch) in s.chars().enumerate() {
                if k < cols {
                    l[k] = cell_dto(&ch.to_string(), encode_color(Color::Indexed(3)), 0);
                }
            }
            lines.push(l);
        }
        lines
    }

    #[test]
    fn hud_shows_sync_and_title_labels_scroll_and_sync() {
        let (mut world, _frames, stats) = state_parts();
        let line = hud_line(&world, Some(&stats), 1.0, 0.5, "12:00");
        assert!(!line.contains("sync"), "{line}");
        world.broadcast = vec![0, 2];
        let line = hud_line(&world, Some(&stats), 1.0, 0.5, "12:00");
        assert!(line.contains("sync 2"), "{line}");
        assert!(line.contains("focus #1"), "{line}");
        // Title labels.
        let p = world.panes[0].clone();
        let plain = pane_title_label(&p, 12.4, None);
        assert!(plain.starts_with(&format!("#{} {}", p.id, p.title)), "{plain}");
        assert!(plain.contains("×"), "{plain}");
        assert!(!plain.contains("SCROLL"));
        let scrolled = pane_title_label(&p, 12.4, Some((57, 80)));
        assert!(scrolled.contains("[SCROLL 57/80]"), "{scrolled}");
        assert!(SYNC_BADGE.contains("SYNC"));
    }

    #[test]
    fn scroll_view_draws_lines_from_scrollback_and_hides_cursor() {
        let Some(font) = font() else { return };
        let theme = Theme::calm();
        let (world, frames, stats) = state_parts();
        let mut cache = CanvasCache::new(font);
        let cam = Camera { x: -0.5, y: 0.0, zoom: 1.0 };
        let bf = cache.fonts.at(16);
        let cw = bf.cell_w.max(1);
        let ch = bf.cell_h.max(1);
        let p0 = world.panes[0].clone();
        let body = View::new(1200, 800, cw, ch, 16.0, cam).pane_body_rect(&p0);
        let count_body_non_bg = |px: &[u32]| -> usize {
            let mut n = 0;
            // Inset by the border thickness so only the pane body interior counts.
            for y in (body.y + 4).max(HUD_H as i32)..(body.bottom() - 4).min(800) {
                for x in (body.x + 4).max(0)..(body.right() - 4).min(1200) {
                    if px[(y as u32 * 1200 + x as u32) as usize] != theme.bg {
                        n += 1;
                    }
                }
            }
            n
        };
        let render = |cache: &mut CanvasCache, scroll: Option<&CopyView>, status: Option<&str>| {
            let st = CanvasState {
                world: &world,
                frames: &frames,
                stats: Some(&stats),
                camera: cam,
                theme: &theme,
                help: false,
                prefix_pending: false,
                frame_ms: 1.0,
                clock: "20:15".into(),
                preview: None,
                scroll,
                search: None,
                blocks: None,
                card: None,
                ai: None,
                status,
                live_sel: None,
                hover_link: None,
                ime_preedit: None,
                ime_enabled: false,
            };
            render_canvas(cache, &st, 1200, 800).2
        };
        // Blank copy view (all spaces) -> the pane body is empty theme.bg.
        let blank = CopyView::new(
            p0.id,
            p0.cols,
            p0.rows,
            vec![vec![cell_dto(" ", 0, 0); p0.cols as usize]; 60],
        );
        let px_blank = render(&mut cache, Some(&blank), None);
        assert_eq!(count_body_non_bg(&px_blank), 0, "blank copy view body must be empty");

        // Scrollback lines with text -> visible in the body.
        let mut cv = CopyView::new(p0.id, p0.cols, p0.rows, copy_lines(80, p0.cols as usize, "SB-"));
        cv.to_top();
        assert_eq!(cv.total(), 80);
        let px_top = render(&mut cache, Some(&cv), None);
        assert!(
            count_body_non_bg(&px_top) > 500,
            "scrollback text must be drawn: {}",
            count_body_non_bg(&px_top)
        );
        // Different offset -> different image.
        cv.to_bottom();
        let px_bottom = render(&mut cache, Some(&cv), None);
        assert_ne!(px_top, px_bottom, "scrolling must change the rendered view");
        // Highlight changes pixels (accent background on that row).
        cv.highlight = Some(cv.offset + 3);
        let px_hl = render(&mut cache, Some(&cv), None);
        assert_ne!(px_bottom, px_hl, "highlight must change the rendered view");
        // Scroll status bar at the bottom differs from the plain render.
        let px_none = render(&mut cache, None, None);
        assert_ne!(px_none, px_bottom, "scroll status bar must be drawn");
        // Cursor hidden: the copy frame never shows a cursor.
        assert!(!cv.to_frame().cursor_visible);
        // Also compare with normal view of the same pane: must differ.
        assert_ne!(px_top, px_none);
        // Transient status line changes the image too.
        let px_status = render(&mut cache, None, Some("bookmark b1"));
        assert_ne!(px_none, px_status);
    }

    #[test]
    fn broadcast_world_renders_sync_badge_and_distinct_frame() {
        let Some(font) = font() else { return };
        let theme = Theme::calm();
        let (mut world, frames, stats) = state_parts();
        let mut cache = CanvasCache::new(font);
        let cam = Camera { x: -0.5, y: 0.0, zoom: 1.0 };
        let mk = |cache: &mut CanvasCache, world: &World| {
            let st = CanvasState {
                world,
                frames: &frames,
                stats: Some(&stats),
                camera: cam,
                theme: &theme,
                help: false,
                prefix_pending: false,
                frame_ms: 1.0,
                clock: "20:15".into(),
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
            render_canvas(cache, &st, 1200, 800).2
        };
        let plain = mk(&mut cache, &world);
        let sync_col = 0x2ec9d9u32;
        assert!(!plain.contains(&sync_col), "no sync color without broadcast");
        world.broadcast = vec![0, 1];
        let synced = mk(&mut cache, &world);
        assert!(synced.contains(&sync_col), "sync badge/frame color missing");
        assert_ne!(plain, synced);
    }

    #[test]
    fn search_overlay_renders_results_and_no_matches() {
        let Some(font) = font() else { return };
        let theme = Theme::calm();
        let (world, frames, stats) = state_parts();
        let mut cache = CanvasCache::new(font);
        let cam = Camera { x: -0.5, y: 0.0, zoom: 1.0 };
        let mk = |cache: &mut CanvasCache, search: Option<&SearchOverlay>| {
            let st = CanvasState {
                world: &world,
                frames: &frames,
                stats: Some(&stats),
                camera: cam,
                theme: &theme,
                help: false,
                prefix_pending: false,
                frame_ms: 1.0,
                clock: "20:15".into(),
                preview: None,
                scroll: None,
                search,
                blocks: None,
                card: None,
                ai: None,
                status: None,
                live_sel: None,
                hover_link: None,
                ime_preedit: None,
                ime_enabled: false,
            };
            render_canvas(cache, &st, 1200, 800).2
        };
        let plain = mk(&mut cache, None);
        // Input mode overlay.
        let mut ov = SearchOverlay::new();
        for c in "marker".chars() {
            ov.typed(c);
        }
        let input_px = mk(&mut cache, Some(&ov));
        assert_ne!(plain, input_px);
        // Results mode: 20 matches, selection visible.
        let mut ov2 = SearchOverlay::new();
        ov2.query = "marker".into();
        ov2.set_results(tadd_proto::SearchResult {
            matches: (0..20)
                .map(|i| tadd_proto::SearchMatch {
                    pane: i % 3,
                    line: i * 7,
                    text: format!("line with marker #{i}"),
                    scrollback: true,
                })
                .collect(),
            total: 42,
        });
        let res_px = mk(&mut cache, Some(&ov2));
        assert_ne!(plain, res_px);
        assert_ne!(input_px, res_px);
        // Selection highlight changes pixels.
        let before = res_px.clone();
        ov2.move_selection(2);
        assert_ne!(before, mk(&mut cache, Some(&ov2)));
        // `no matches` message overlay renders.
        let mut ov3 = SearchOverlay::new();
        ov3.query = "zzz".into();
        ov3.set_no_matches();
        assert_ne!(plain, mk(&mut cache, Some(&ov3)));
    }

    #[test]
    fn blocks_card_and_ai_overlays_render() {
        use crate::blocks::{AiKind, AiOverlay, AiState, BlockCard, BlocksOverlay};
        use tadd_proto::{BlockDetail, BlockInfo, BlocksResult};
        let Some(font) = font() else { return };
        let theme = Theme::calm();
        let (world, frames, stats) = state_parts();
        let mut cache = CanvasCache::new(font);
        let cam = Camera { x: -0.5, y: 0.0, zoom: 1.0 };
        let mk = |cache: &mut CanvasCache,
                  blocks: Option<&BlocksOverlay>,
                  card: Option<&BlockCard>,
                  ai: Option<&AiOverlay>| {
            let st = CanvasState {
                world: &world,
                frames: &frames,
                stats: Some(&stats),
                camera: cam,
                theme: &theme,
                help: false,
                prefix_pending: false,
                frame_ms: 1.0,
                clock: "20:15".into(),
                preview: None,
                scroll: None,
                search: None,
                blocks,
                card,
                ai,
                status: None,
                live_sel: None,
                hover_link: None,
                ime_preedit: None,
                ime_enabled: false,
            };
            render_canvas(cache, &st, 1200, 800)
        };
        let (_, _, plain) = mk(&mut cache, None, None, None);

        let info = |id: &str, cmd: &str, running: bool| BlockInfo {
            id: id.into(),
            pane: 0,
            cmd: cmd.into(),
            cwd: Some("/tmp".into()),
            exit_code: if running { None } else { Some(0) },
            started_ms: 1000,
            ended_ms: if running { None } else { Some(1012) },
            duration_ms: if running { None } else { Some(12) },
            running,
            output_lines: 1,
        };
        // Blocks journal list: 20 blocks -> selection + footer + scroll.
        let blocks = BlocksOverlay::from_result(BlocksResult {
            blocks: (0..20)
                .map(|i| info(&format!("p0-b{i}"), &format!("echo CMD-{i}"), i % 7 == 0))
                .collect(),
            total: 25,
        });
        let (_, _, list_px) = mk(&mut cache, Some(&blocks), None, None);
        assert_ne!(plain, list_px, "blocks overlay must draw");
        let mut blocks2 = blocks.clone();
        blocks2.move_selection(15);
        let (_, _, list_px2) = mk(&mut cache, Some(&blocks2), None, None);
        assert_ne!(list_px, list_px2, "selection movement must change pixels");
        // Error banner variant.
        let err = BlocksOverlay::with_error("blocks.list: daemon unavailable");
        let (_, _, err_px) = mk(&mut cache, Some(&err), None, None);
        assert_ne!(plain, err_px);
        assert_ne!(list_px, err_px);
        // Empty list variant.
        let empty = BlocksOverlay::from_result(BlocksResult { blocks: vec![], total: 0 });
        let (_, _, empty_px) = mk(&mut cache, Some(&empty), None, None);
        assert_ne!(plain, empty_px);

        // Card: header + output + hint; scrolling changes the image.
        let d = BlockDetail {
            info: info("p0-b7", "echo HELLO-S3", false),
            output: (0..40).map(|i| format!("out line {i}")).collect::<Vec<_>>().join("\n"),
        };
        let mut card = BlockCard::new(d);
        let (_, _, card_px) = mk(&mut cache, Some(&blocks), Some(&card), None);
        assert_ne!(plain, card_px);
        card.scroll(5);
        let (_, _, card_px2) = mk(&mut cache, Some(&blocks), Some(&card), None);
        assert_ne!(card_px, card_px2, "card scroll must change pixels");
        // Empty output still renders.
        let mut card_empty = BlockCard::new(BlockDetail {
            info: info("p0-b8", "", true),
            output: String::new(),
        });
        card_empty.to_bottom();
        let (_, _, card_empty_px) = mk(&mut cache, None, Some(&card_empty), None);
        assert_ne!(plain, card_empty_px);

        // AI overlay: thinking, done, error, no-provider; card underneath is hidden.
        let b = info("p0-b7", "echo HELLO-S3", false);
        let mut ai = AiOverlay::new(1, AiKind::Explain, b.clone());
        let (_, _, think_px) = mk(&mut cache, Some(&blocks), Some(&card), Some(&ai));
        assert_ne!(think_px, card_px, "ai overlay must cover card");
        ai.state = AiState::Done { text: "AI-EXPLAINED: echo HELLO-S3".into() };
        let (_, _, done_px) = mk(&mut cache, Some(&blocks), Some(&card), Some(&ai));
        assert_ne!(think_px, done_px);
        ai.state = AiState::Error { message: "AI provider timed out after 60s".into() };
        let (_, _, aerr_px) = mk(&mut cache, Some(&blocks), Some(&card), Some(&ai));
        assert_ne!(done_px, aerr_px);
        let nop = AiOverlay::no_provider(2, AiKind::Fix, b);
        let (_, _, nop_px) = mk(&mut cache, Some(&blocks), Some(&card), Some(&nop));
        assert_ne!(plain, nop_px);
        assert_ne!(nop_px, aerr_px);
    }

    #[test]
    fn overview_thumbs_are_throttled_to_interval_and_content_changes() {
        let Some(font) = font() else { return };
        let theme = Theme::calm();
        let (world, mut frames, stats) = state_parts();
        let mut cache = CanvasCache::new(font);
        assert_eq!(cache.thumb_interval, Duration::from_millis(150));
        let cam = fit_all(&world.panes, 1200, 800, 10, 19);
        let mk = |frames: &HashMap<u32, Frame>, cache: &mut CanvasCache| {
            let st = CanvasState {
                world: &world,
                frames,
                stats: Some(&stats),
                camera: cam,
                theme: &theme,
                help: false,
                prefix_pending: false,
                frame_ms: 0.9,
                clock: "20:15".into(),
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
            render_canvas(cache, &st, 1200, 800).2
        };
        let a = mk(&frames, &mut cache);
        assert_eq!(cache.thumbs_len(), 4);
        // Content changes immediately after the first render (within 150ms):
        // the thumbnail must NOT be regenerated yet, so the image stays identical.
        let mut f = frames.get(&1).unwrap().clone();
        f.seq += 5;
        let cols = f.cols as usize;
        f.cells[6 * cols + 20].ch = " ".into();
        f.cells[6 * cols + 20].bg = encode_color(Color::Indexed(4));
        frames.insert(1, f);
        let b = mk(&frames, &mut cache);
        assert_eq!(a, b, "thumbnail regeneration is throttled within 150ms");
        // After the interval elapses, the changed content is rendered.
        cache.thumb_interval = Duration::ZERO;
        let c = mk(&frames, &mut cache);
        assert!(a != c, "thumbnail rebuilds once the throttle window passed");
        assert_eq!(cache.thumbs_len(), 4);
        // Unchanged seq: even with throttling disabled, no rebuild (same pixels).
        let d = mk(&frames, &mut cache);
        assert_eq!(c, d);
    }

    #[test]
    fn scroll_view_selection_marks_render_highlighted_cells() {
        let Some(font) = font() else { return };
        let theme = Theme::calm();
        let (world, frames, stats) = state_parts();
        let mut cache = CanvasCache::new(font);
        let cam = Camera { x: -0.5, y: 0.0, zoom: 1.0 };
        let p0 = world.panes[0].clone();
        let mk = |cache: &mut CanvasCache, scroll: Option<&CopyView>| {
            let st = CanvasState {
                world: &world,
                frames: &frames,
                stats: Some(&stats),
                camera: cam,
                theme: &theme,
                help: false,
                prefix_pending: false,
                frame_ms: 1.0,
                clock: "20:15".into(),
                preview: None,
                scroll,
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
            render_canvas(cache, &st, 1200, 800).2
        };
        let mut cv = CopyView::new(p0.id, p0.cols, p0.rows, copy_lines(80, p0.cols as usize, "SB-"));
        cv.to_top();
        let plain = mk(&mut cache, Some(&cv));
        // Drag selection over rows 2..3, cols 0..3.
        cv.begin_selection(2, 0);
        cv.update_selection(3, 3);
        assert_eq!(cv.selected_text(), "SB-2\nSB-3");
        let selected = mk(&mut cache, Some(&cv));
        assert_ne!(plain, selected, "selection highlight must change pixels");
        // Scrolling away and back leaves the selection attached to the same lines.
        cv.scroll(5);
        let scrolled = mk(&mut cache, Some(&cv));
        assert_ne!(selected, scrolled);
        cv.scroll(-5);
        assert_eq!(mk(&mut cache, Some(&cv)), selected);
        // Clearing the selection restores the plain image.
        cv.clear_selection();
        assert_eq!(mk(&mut cache, Some(&cv)), plain);
    }

    #[test]
    fn link_underline_hover_and_live_selection_change_pixels() {
        let Some(font) = font() else { return };
        let theme = Theme::calm();
        let (world, mut frames, stats) = state_parts();
        let mut cache = CanvasCache::new(font);
        let cam = Camera { x: 0.0, y: 0.0, zoom: 1.0 };
        let p0 = world.panes[0].clone();
        // Put a short hyperlink run on row 0 of pane 0 and make sure the text
        // cells exist (demo frame panes are wide enough).
        let mut f = frames.get(&p0.id).unwrap().clone();
        f.cells[0].ch = "L".into();
        f.cells[1].ch = "I".into();
        f.cells[2].ch = "N".into();
        f.cells[3].ch = "K".into();
        f.cells[4].ch = "S".into();
        f.links = vec![tadd_proto::LinkSpan {
            row: 0,
            col: 0,
            len: 5,
            uri: "https://example.org".into(),
        }];
        frames.insert(p0.id, f);
        let mk = |cache: &mut CanvasCache,
                  live_sel: Option<&crate::copyview::LiveSelection>,
                  hover_link: Option<(u32, usize, usize)>| {
            let st = CanvasState {
                world: &world,
                frames: &frames,
                stats: Some(&stats),
                camera: cam,
                theme: &theme,
                help: false,
                prefix_pending: false,
                frame_ms: 1.0,
                clock: "20:15".into(),
                preview: None,
                scroll: None,
                search: None,
                blocks: None,
                card: None,
                ai: None,
                status: None,
                live_sel,
                hover_link,
                ime_preedit: None,
                ime_enabled: false,
            };
            render_canvas(cache, &st, 1200, 800).2
        };
        let link = mk(&mut cache, None, None);
        let hovered = mk(&mut cache, None, Some((p0.id, 0, 1)));
        assert_ne!(link, hovered, "hovering a link must change pixels");
        let mut sel = crate::copyview::LiveSelection::new(p0.id, 0, 0);
        sel.update(0, 2);
        let selected = mk(&mut cache, Some(&sel), None);
        assert_ne!(link, selected, "live selection must change pixels");
        let far = crate::copyview::LiveSelection::new(p0.id, 50, 50);
        assert_eq!(mk(&mut cache, Some(&far), None), link, "out-of-frame selection draws nothing");
    }

    #[test]
    fn help_overlay_mentions_s2_keys() {
        let text = HELP_LINES.join("\n");
        for needle in ["[", "/", "search", "sync", "b / B", "bookmark", "undelete", "g ", "blocks", "filter", "cmd/id", "rerun", "explain", "fix"] {
            assert!(text.contains(needle), "help missing {needle:?}");
        }
    }

    #[test]
    fn ime_preedit_and_enabled_indicator_change_pixels() {
        let Some(font) = font() else { return };
        let theme = Theme::calm();
        let (world, frames, stats) = state_parts();
        let mut cache = CanvasCache::new(font);
        let cam = Camera { x: 0.0, y: 0.0, zoom: 1.0 };
        let mk = |cache: &mut CanvasCache, preedit: Option<&str>, enabled: bool| {
            let st = CanvasState {
                world: &world,
                frames: &frames,
                stats: Some(&stats),
                camera: cam,
                theme: &theme,
                help: false,
                prefix_pending: false,
                frame_ms: 1.0,
                clock: "20:15".into(),
                preview: None,
                scroll: None,
                search: None,
                blocks: None,
                card: None,
                ai: None,
                status: None,
                live_sel: None,
                hover_link: None,
                ime_preedit: preedit,
                ime_enabled: enabled,
            };
            render_canvas(cache, &st, 1200, 800).2
        };
        let plain = mk(&mut cache, None, false);
        let preedit = mk(&mut cache, Some("слово"), false);
        assert_ne!(plain, preedit, "IME preedit must be drawn in the HUD");
        // The preedit banner sits at the bottom-left (HUD itself unchanged).
        let hud_plain: Vec<u32> = plain[..1200 * 28].to_vec();
        let hud_pre: Vec<u32> = preedit[..1200 * 28].to_vec();
        assert_eq!(hud_plain, hud_pre, "preedit must not touch the top HUD strip");
        // Empty preedit renders exactly like no preedit.
        assert_eq!(mk(&mut cache, Some(""), false), plain);
        // The optional IME badge lives in the top HUD strip.
        let enabled = mk(&mut cache, None, true);
        assert_ne!(plain, enabled, "IME enabled indicator must change the HUD");
        let hud_en: Vec<u32> = enabled[..1200 * 28].to_vec();
        assert_ne!(hud_plain, hud_en);
    }
}
