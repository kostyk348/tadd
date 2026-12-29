//! # tadd-proto
//!
//! Wire types for the tadd daemon and its clients.
//!
//! Transport: Unix domain socket, one JSON object per line (`\n`-terminated).
//! Request:  `{"id": 1, "method": "attach", "params": {...}}`
//! Response: `{"id": 1, "ok": true, "data": {...}}` or `{"id":1,"ok":false,"error":"..."}`
//! Event:    `{"event": "frame", "data": {...}}` (no `id` field)
//!
//! Methods (v2, S1):
//!   ping                         -> {"pong": true, "version": 2}
//!   session.list                 -> {"sessions": [SessionInfo]}   (per-session summary of pane 0)
//!   session.new                  (NewSessionParams) -> NewSessionResult
//!   session.kill                 (SessionRef) -> {}
//!   attach                       (AttachParams) -> AttachResult {frame (pane 0), world}
//!      registers the connection for frame/layout/stats/exit/bell events of the session
//!   detach                       (SessionRef) -> {}
//!   input                        (InputParams {session, pane?, data}) -> {}
//!   resize                       (ResizeParams {session, pane?, cols, rows}) -> {"frame": Frame}
//!      (resizes the pane's PTY + screen; pane defaults to 0)
//!   snapshot                     (SnapshotParams {session, pane?, scrollback}) -> Snapshot
//!   wait                         (WaitParams {session, pane?, contains?, idle_ms?, timeout_ms}) -> WaitResult
//!   signal                       (SignalParams {session, pane?, signal}) -> {}
//!   world.get                    (SessionRef) -> World
//!   camera.set                   (CameraSetParams) -> World
//!   pane.new                     (PaneNewParams {session, x?,y?,cols?,rows?,shell?,cwd?,argv?,env?,near?,dir?,focus?}) -> PaneNewResult {pane, world}
//!   pane.set_geometry            (PaneGeometryParams {session, pane, x, y, cols, rows}) -> World
//!   pane.move                    (PaneMoveParams {session, pane, x, y}) -> World
//!   pane.close                   (PaneRef) -> World
//!   pane.focus                   (PaneRef) -> World  (also clears the pane's attention flag)
//!   split                        (SplitParams {session, near, dir, cols?, rows?, shell?, cwd?, argv?}) -> PaneNewResult
//!   bookmark.add                 (BookmarkAddParams) -> World
//!   bookmark.remove              (BookmarkRemoveParams) -> World
//!
//! Events:
//!   "frame"  (Frame: session, pane, cells, cursor, title, modes, seq)
//!   "layout" (World: panes geometry/state, camera, focus, bookmarks)
//!   "stats"  (Stats: per-pane cpu_pct, system cpu_pct, mem_used_mb, mem_total_mb)
//!   "exit"   (ExitInfo {session, pane, code})
//!   "bell"   (PaneEvent {session, pane})
//!
//! v0/v1 compatibility: all pane fields default to pane 0; `attach` no longer
//! resizes a pane from the client window (canvas geometry is authoritative).

use serde::{Deserialize, Serialize};
use tadd_vt::{Color, Screen};

pub const PROTO_VERSION: u32 = 4;

// ---------------------------------------------------------------- envelopes

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct Req {
    pub id: u64,
    pub method: String,
    #[serde(default)]
    pub params: serde_json::Value,
}

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct Resp {
    pub id: u64,
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct Evt {
    pub event: String,
    pub data: serde_json::Value,
}

impl Resp {
    pub fn ok(id: u64, data: serde_json::Value) -> Self {
        Resp { id, ok: true, data: Some(data), error: None }
    }
    pub fn err(id: u64, msg: impl Into<String>) -> Self {
        Resp { id, ok: false, data: None, error: Some(msg.into()) }
    }
}

impl Evt {
    pub fn new(event: &str, data: serde_json::Value) -> Self {
        Evt { event: event.to_string(), data }
    }
}

// ---------------------------------------------------------------- colors

/// Compact color encoding on the wire:
/// 0 = default, 1..=256 = indexed (0..=255), otherwise 0x01RRGGBB = RGB.
pub fn encode_color(c: Color) -> u32 {
    match c {
        Color::Default => 0,
        Color::Indexed(i) => 1 + i as u32,
        Color::Rgb(r, g, b) => 0x0100_0000 | ((r as u32) << 16) | ((g as u32) << 8) | b as u32,
    }
}

pub fn decode_color(v: u32) -> Color {
    if v == 0 {
        Color::Default
    } else if v < 0x0100_0000 {
        Color::Indexed((v - 1).min(255) as u8)
    } else {
        Color::Rgb(((v >> 16) & 0xff) as u8, ((v >> 8) & 0xff) as u8, (v & 0xff) as u8)
    }
}

// ---------------------------------------------------------------- frame

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct CellDto {
    pub ch: String,
    pub fg: u32,
    pub bg: u32,
    pub a: u16,
}

impl CellDto {
    pub fn from_cell(c: &tadd_vt::Cell) -> Self {
        CellDto {
            ch: c.ch.to_string(),
            fg: encode_color(c.fg),
            bg: encode_color(c.bg),
            a: c.attrs,
        }
    }
    pub fn text(&self) -> &str {
        if self.a & tadd_vt::attrs::WIDE_CONT != 0 {
            ""
        } else {
            &self.ch
        }
    }
}

/// One horizontal run of cells carrying an OSC 8 hyperlink.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct LinkSpan {
    pub row: u16,
    pub col: u16,
    /// Number of cells in the run (>= 1).
    pub len: u16,
    pub uri: String,
}

/// OSC 52 clipboard payload captured by the terminal (`data` is base64 as sent).
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct Osc52ClipDto {
    pub target: String,
    pub data: String,
}

/// Full screen image of one pane.
#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct Frame {
    pub session: String,
    /// Pane id inside the session (0 for the first/S0 pane).
    #[serde(default)]
    pub pane: u32,
    pub cols: u16,
    pub rows: u16,
    /// [row, col]
    pub cursor: [u16; 2],
    pub cursor_visible: bool,
    pub title: String,
    pub alt: bool,
    pub app_cursor_keys: bool,
    pub bracketed_paste: bool,
    /// DECSCUSR cursor shape (0/1 block, 2 steady block, 3 underline, 4 steady underline, 5 bar, 6 steady bar).
    #[serde(default)]
    pub cursor_shape: u8,
    /// Kitty keyboard protocol flags (0 = off).
    #[serde(default)]
    pub kitty_flags: u16,
    /// OSC 8 hyperlinks on the visible screen (row-major runs of cells sharing one URI).
    #[serde(default)]
    pub links: Vec<LinkSpan>,
    /// Mouse reporting mode bits (DECSET 1000/1002/1003 -> bits 1/2/4, 1006 SGR -> bit 8).
    #[serde(default)]
    pub mouse_mode: u16,
    /// Last accepted OSC 52 clipboard set (client applies it only with TADD_OSC52=1).
    #[serde(default)]
    pub osc52: Option<Osc52ClipDto>,
    /// Monotonic counter of accepted OSC 52 sets (cleared by RIS).
    #[serde(default)]
    pub osc52_seq: u64,
    pub seq: u64,
    pub scrollback_len: u32,
    /// rows*cols cells, row-major
    pub cells: Vec<CellDto>,
}

impl Frame {
    /// Build a frame for pane 0 (S0 compatibility).
    pub fn from_screen(session: &str, s: &Screen, seq: u64) -> Self {
        Frame::from_screen_pane(session, 0, s, seq)
    }

    pub fn from_screen_pane(session: &str, pane: u32, s: &Screen, seq: u64) -> Self {
        let (cr, cc) = s.cursor();
        Frame {
            session: session.to_string(),
            pane,
            cols: s.cols() as u16,
            rows: s.rows() as u16,
            cursor: [cr as u16, cc as u16],
            cursor_visible: s.cursor_visible(),
            title: s.title().to_string(),
            alt: s.alt_screen(),
            app_cursor_keys: s.app_cursor_keys(),
            bracketed_paste: s.bracketed_paste(),
            cursor_shape: s.cursor_shape(),
            kitty_flags: s.kitty_flags(),
            mouse_mode: s.mouse_mode(),
            osc52: s.osc52().map(|c| Osc52ClipDto {
                target: c.target.clone(),
                data: c.data.clone(),
            }),
            osc52_seq: s.osc52_seq(),
            links: s
                .hyperlink_spans()
                .into_iter()
                .map(|h| LinkSpan {
                    row: h.row as u16,
                    col: h.col as u16,
                    len: h.len as u16,
                    uri: h.uri,
                })
                .collect(),
            seq,
            scrollback_len: s.scrollback_len() as u32,
            cells: s.cells().iter().map(CellDto::from_cell).collect(),
        }
    }

    /// Reconstruct plain text of the visible screen (trailing blanks trimmed).
    pub fn text(&self) -> String {
        let cols = self.cols as usize;
        let rows = self.rows as usize;
        let mut out = String::new();
        for r in 0..rows {
            if r > 0 {
                out.push('\n');
            }
            let mut line = String::new();
            for c in 0..cols {
                if let Some(cell) = self.cells.get(r * cols + c) {
                    line.push_str(cell.text());
                }
            }
            let trimmed = line.trim_end().len();
            line.truncate(trimmed);
            out.push_str(&line);
        }
        out
    }

    pub fn cell(&self, row: usize, col: usize) -> Option<&CellDto> {
        let cols = self.cols as usize;
        if row >= self.rows as usize || col >= cols {
            return None;
        }
        self.cells.get(row * cols + col)
    }
}

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct Snapshot {
    pub frame: Frame,
    /// Scrollback lines as cells (oldest first), present when requested.
    #[serde(default)]
    pub scrollback: Vec<Vec<CellDto>>,
    /// Plain text of scrollback + screen, present when requested.
    #[serde(default)]
    pub scrollback_text: String,
}

pub fn line_to_dto(line: &[tadd_vt::Cell]) -> Vec<CellDto> {
    line.iter().map(CellDto::from_cell).collect()
}

// ---------------------------------------------------------------- world (S1)

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq)]
pub struct Camera {
    /// World top-left corner of the viewport, in cells (fractional).
    pub x: f32,
    pub y: f32,
    /// 1.0 = one world cell is one screen-font cell.
    pub zoom: f32,
}

impl Default for Camera {
    fn default() -> Self {
        Camera { x: 0.0, y: 0.0, zoom: 1.0 }
    }
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct Bookmark {
    pub name: String,
    pub x: f32,
    pub y: f32,
    pub zoom: f32,
}

/// One pane on the session's canvas. Coordinates/sizes are in cells.
#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct PaneInfo {
    pub id: u32,
    pub x: i32,
    pub y: i32,
    pub cols: u16,
    pub rows: u16,
    pub title: String,
    pub shell: String,
    pub cwd: Option<String>,
    pub argv: Option<Vec<String>>,
    pub alive: bool,
    pub exit_code: Option<i32>,
    /// Set on bell / non-zero exit; cleared by `pane.focus`.
    pub attention: bool,
    pub cpu_pct: f32,
}

/// The session's canvas state (pushed as the `layout` event).
#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct World {
    pub session: String,
    pub panes: Vec<PaneInfo>,
    pub camera: Camera,
    pub focus: Option<u32>,
    pub bookmarks: Vec<Bookmark>,
    /// Panes whose PTY receives a copy of every `input` sent to any pane in
    /// this list (tmux synchronize-panes / broadcast mode). Empty = off.
    #[serde(default)]
    pub broadcast: Vec<u32>,
}

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct PaneStat {
    pub pane: u32,
    pub cpu_pct: f32,
}

/// System + per-pane vitals (pushed as the `stats` event ~2 Hz).
#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct Stats {
    pub session: String,
    pub panes: Vec<PaneStat>,
    /// Whole-system CPU usage, 0..=100 * ncores (load-style, may exceed 100).
    pub cpu_pct: f32,
    pub mem_used_mb: u64,
    pub mem_total_mb: u64,
}

// ---------------------------------------------------------------- params

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct SessionRef {
    pub session: String,
}

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct PaneRef {
    pub session: String,
    #[serde(default)]
    pub pane: u32,
}

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct SessionInfo {
    pub name: String,
    pub cols: u16,
    pub rows: u16,
    pub alive: bool,
    pub pid: i32,
    pub shell: String,
    pub title: String,
    #[serde(default)]
    pub panes: u32,
}

#[derive(Serialize, Deserialize, Debug, Clone, Default)]
pub struct NewSessionParams {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub shell: Option<String>,
    #[serde(default)]
    pub cwd: Option<String>,
    #[serde(default)]
    pub cols: Option<u16>,
    #[serde(default)]
    pub rows: Option<u16>,
    /// Explicit argv: spawn this instead of the interactive shell.
    #[serde(default)]
    pub argv: Option<Vec<String>>,
    #[serde(default)]
    pub env: Vec<(String, String)>,
}

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct NewSessionResult {
    pub session: String,
}

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct AttachParams {
    pub session: String,
    #[serde(default)]
    pub cols: u16,
    #[serde(default)]
    pub rows: u16,
}

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct AttachResult {
    pub frame: Frame,
    #[serde(default)]
    pub world: Option<World>,
}

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct InputParams {
    pub session: String,
    #[serde(default)]
    pub pane: u32,
    /// Raw bytes to write to the PTY.
    pub data: Vec<u8>,
}

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct ResizeParams {
    pub session: String,
    #[serde(default)]
    pub pane: u32,
    pub cols: u16,
    pub rows: u16,
}

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct SnapshotParams {
    pub session: String,
    #[serde(default)]
    pub pane: u32,
    #[serde(default)]
    pub scrollback: bool,
}

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct WaitParams {
    pub session: String,
    #[serde(default)]
    pub pane: u32,
    /// Wait until the screen text contains this substring (plain text search).
    #[serde(default)]
    pub contains: Option<String>,
    /// Or wait until the screen was unchanged for this many ms.
    #[serde(default)]
    pub idle_ms: Option<u64>,
    pub timeout_ms: u64,
}

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct WaitResult {
    pub matched: bool,
    /// "contains" | "idle" | "timeout"
    pub reason: String,
    pub frame: Frame,
}

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct SignalParams {
    pub session: String,
    #[serde(default)]
    pub pane: u32,
    /// "int" | "term" | "kill" | "hup"
    pub signal: String,
}

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct ExitInfo {
    pub session: String,
    #[serde(default)]
    pub pane: u32,
    pub code: i32,
}

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct PaneEvent {
    pub session: String,
    pub pane: u32,
}

// ---------------------------------------------------------------- pane/world ops

#[derive(Serialize, Deserialize, Debug, Clone, Default)]
pub struct PaneNewParams {
    pub session: String,
    #[serde(default)]
    pub x: Option<i32>,
    #[serde(default)]
    pub y: Option<i32>,
    #[serde(default)]
    pub cols: Option<u16>,
    #[serde(default)]
    pub rows: Option<u16>,
    #[serde(default)]
    pub shell: Option<String>,
    #[serde(default)]
    pub cwd: Option<String>,
    #[serde(default)]
    pub argv: Option<Vec<String>>,
    #[serde(default)]
    pub env: Vec<(String, String)>,
    /// Create next to this pane (split) when x/y are not given.
    #[serde(default)]
    pub near: Option<u32>,
    /// "right" (default) | "down"
    #[serde(default)]
    pub dir: Option<String>,
    /// Make the new pane focused (default true).
    #[serde(default)]
    pub focus: Option<bool>,
}

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct PaneNewResult {
    pub pane: u32,
    pub world: World,
}

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct PaneGeometryParams {
    pub session: String,
    pub pane: u32,
    pub x: i32,
    pub y: i32,
    pub cols: u16,
    pub rows: u16,
}

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct PaneMoveParams {
    pub session: String,
    pub pane: u32,
    pub x: i32,
    pub y: i32,
}

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct CameraSetParams {
    pub session: String,
    pub x: f32,
    pub y: f32,
    pub zoom: f32,
}

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct BookmarkAddParams {
    pub session: String,
    pub name: String,
    pub x: f32,
    pub y: f32,
    pub zoom: f32,
}

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct BookmarkRemoveParams {
    pub session: String,
    pub name: String,
}

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct SplitParams {
    pub session: String,
    pub near: u32,
    /// "right" | "down"
    pub dir: String,
    #[serde(default)]
    pub cols: Option<u16>,
    #[serde(default)]
    pub rows: Option<u16>,
    #[serde(default)]
    pub shell: Option<String>,
    #[serde(default)]
    pub cwd: Option<String>,
    #[serde(default)]
    pub argv: Option<Vec<String>>,
}

// ---------------------------------------------------------------- S2: sessions max

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct BroadcastSetParams {
    pub session: String,
    /// Pane ids in the broadcast set; empty disables broadcast. Unknown ids -> error.
    #[serde(default)]
    pub panes: Vec<u32>,
}

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct SearchParams {
    pub session: String,
    /// Restrict to one pane; None = all panes of the session.
    #[serde(default)]
    pub pane: Option<u32>,
    /// Case-insensitive substring.
    pub query: String,
    /// Max matches (default 200, clamped to 1000).
    #[serde(default)]
    pub limit: Option<u32>,
}

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct SearchMatch {
    pub pane: u32,
    /// 0-based line index in `scrollback ++ screen` (see `scrollback` flag).
    pub line: u32,
    pub text: String,
    /// true when the line is in the pane's scrollback (not on the current screen).
    #[serde(default)]
    pub scrollback: bool,
}

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct SearchResult {
    pub matches: Vec<SearchMatch>,
    /// Total matches found (may exceed `matches.len()` when limited).
    pub total: u32,
}

/// One pane of a recipe (`taddctl up FILE.toml`).
#[derive(Serialize, Deserialize, Debug, Clone, Default)]
pub struct RecipePane {
    #[serde(default)]
    pub x: Option<i32>,
    #[serde(default)]
    pub y: Option<i32>,
    #[serde(default)]
    pub cols: Option<u16>,
    #[serde(default)]
    pub rows: Option<u16>,
    #[serde(default)]
    pub shell: Option<String>,
    #[serde(default)]
    pub cwd: Option<String>,
    #[serde(default)]
    pub argv: Option<Vec<String>>,
    /// Command line typed into the pane after spawn (text + Enter).
    #[serde(default)]
    pub command: Option<String>,
}

#[derive(Serialize, Deserialize, Debug, Clone, Default)]
pub struct Recipe {
    #[serde(default)]
    pub name: Option<String>,
    /// Optional camera pose to apply after building the world.
    #[serde(default)]
    pub camera: Option<Camera>,
    pub panes: Vec<RecipePane>,
}

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct RecipeApplyParams {
    /// Session to rebuild; None = "main".
    #[serde(default)]
    pub session: Option<String>,
    pub recipe: Recipe,
}

/// Undo close: re-create the most recently closed pane (or a specific one by id)
/// with its last screen + scrollback restored and a fresh shell/argv attached.
#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct PaneUndeleteParams {
    pub session: String,
    /// Closed pane id; None = the most recently closed pane of the session.
    #[serde(default)]
    pub pane: Option<u32>,
}

// ---------------------------------------------------------------- S3: command blocks

/// One command block of the shell-integration journal (OSC 133 A/B/C/D),
/// plus the fallback input-derived command line when the shell doesn't emit markers.
#[derive(Serialize, Deserialize, Debug, Clone, Default)]
pub struct BlockInfo {
    /// Session-unique id, e.g. "p0-b7" (pane 0, block 7).
    pub id: String,
    pub pane: u32,
    /// Command line (from typed input before OSC 133;C, or "" while the prompt is open).
    #[serde(default)]
    pub cmd: String,
    /// Working directory at prompt start (last OSC 7), when known.
    #[serde(default)]
    pub cwd: Option<String>,
    /// Exit code from OSC 133;D;<code>, when the command finished through a shell with integration.
    #[serde(default)]
    pub exit_code: Option<i32>,
    /// Unix milliseconds when the prompt was shown (block start).
    pub started_ms: u64,
    /// Unix milliseconds when OSC 133;D arrived (command finished).
    #[serde(default)]
    pub ended_ms: Option<u64>,
    /// ended_ms - started_ms, when finished.
    #[serde(default)]
    pub duration_ms: Option<u64>,
    /// true until OSC 133;D (or the shell exits).
    #[serde(default)]
    pub running: bool,
    /// Number of lines captured as output for this block.
    #[serde(default)]
    pub output_lines: usize,
}

/// Full block with its captured output text.
#[derive(Serialize, Deserialize, Debug, Clone, Default)]
pub struct BlockDetail {
    #[serde(flatten)]
    pub info: BlockInfo,
    #[serde(default)]
    pub output: String,
}

/// `blocks.list`: recent blocks of a session, newest first.
#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct BlocksParams {
    /// Session; None = "main".
    #[serde(default)]
    pub session: Option<String>,
    /// Restrict to one pane; None = all panes.
    #[serde(default)]
    pub pane: Option<u32>,
    /// Max blocks (default 50, clamped to 500).
    #[serde(default)]
    pub limit: Option<u32>,
}

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct BlocksResult {
    pub blocks: Vec<BlockInfo>,
    /// Total blocks held in the session journal (before limiting).
    pub total: usize,
}

/// `block.get`: one block with its output text.
#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct BlockGetParams {
    #[serde(default)]
    pub session: Option<String>,
    pub id: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frame_from_screen_pane_carries_mouse_mode() {
        let mut s = Screen::new(20, 3);
        let f = Frame::from_screen_pane("main", 1, &s, 7);
        assert_eq!(f.pane, 1);
        assert_eq!(f.mouse_mode, 0);
        s.feed(b"\x1b[?1000h\x1b[?1006h");
        let f = Frame::from_screen_pane("main", 1, &s, 8);
        assert_eq!(f.mouse_mode, 9, "1000+1006 bits must reach Frame");
        s.feed(b"\x1b[?1002h\x1b[?1003h");
        let f = Frame::from_screen_pane("main", 0, &s, 9);
        assert_eq!(f.mouse_mode, 15);
        s.feed(b"\x1bc");
        let f = Frame::from_screen_pane("main", 0, &s, 10);
        assert_eq!(f.mouse_mode, 0, "RIS clears mouse_mode in Frame");
    }

    #[test]
    fn frame_mouse_mode_defaults_when_absent() {
        // Old peers omitting `mouse_mode` must still deserialize (0).
        let mut s = Screen::new(4, 2);
        s.feed(b"\x1b[?1000h");
        let f = Frame::from_screen_pane("main", 0, &s, 1);
        let mut v = serde_json::to_value(&f).unwrap();
        assert_eq!(v["mouse_mode"], serde_json::json!(1));
        v.as_object_mut().unwrap().remove("mouse_mode");
        let back: Frame = serde_json::from_value(v).unwrap();
        assert_eq!(back.mouse_mode, 0);
    }

    #[test]
    fn frame_from_screen_pane_carries_osc52() {
        let mut s = Screen::new(20, 3);
        let f = Frame::from_screen_pane("main", 1, &s, 7);
        assert!(f.osc52.is_none());
        assert_eq!(f.osc52_seq, 0);

        s.feed(b"\x1b]52;c;SGVsbG8=\x07");
        let f = Frame::from_screen_pane("main", 1, &s, 8);
        assert_eq!(
            f.osc52,
            Some(Osc52ClipDto { target: "c".into(), data: "SGVsbG8=".into() })
        );
        assert_eq!(f.osc52_seq, 1);

        s.feed(b"\x1b]52;p;V29ybGQ=\x07");
        let f = Frame::from_screen_pane("main", 1, &s, 9);
        assert_eq!(
            f.osc52,
            Some(Osc52ClipDto { target: "p".into(), data: "V29ybGQ=".into() })
        );
        assert_eq!(f.osc52_seq, 2);

        s.feed(b"\x1b]52;c;\x07");
        let f = Frame::from_screen_pane("main", 1, &s, 10);
        assert_eq!(
            f.osc52,
            Some(Osc52ClipDto { target: "c".into(), data: String::new() })
        );
        assert_eq!(f.osc52_seq, 3);

        s.feed(b"\x1bc");
        let f = Frame::from_screen_pane("main", 1, &s, 11);
        assert!(f.osc52.is_none(), "RIS clears osc52 in Frame");
        assert_eq!(f.osc52_seq, 0, "RIS resets osc52_seq in Frame");
    }

    #[test]
    fn frame_osc52_defaults_when_absent() {
        let mut s = Screen::new(4, 2);
        s.feed(b"\x1b]52;c;SGVsbG8=\x07");
        let f = Frame::from_screen_pane("main", 0, &s, 1);
        let mut v = serde_json::to_value(&f).unwrap();
        assert_eq!(
            v["osc52"],
            serde_json::json!({"target": "c", "data": "SGVsbG8="})
        );
        assert_eq!(v["osc52_seq"], serde_json::json!(1));
        // Old peers omitting both fields must still deserialize.
        v.as_object_mut().unwrap().remove("osc52");
        v.as_object_mut().unwrap().remove("osc52_seq");
        let back: Frame = serde_json::from_value(v).unwrap();
        assert!(back.osc52.is_none());
        assert_eq!(back.osc52_seq, 0);
    }
}
