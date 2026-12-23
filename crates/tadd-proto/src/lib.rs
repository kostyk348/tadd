//! # tadd-proto
//!
//! Wire types for the tadd daemon and its clients.
//!
//! Transport: Unix domain socket, one JSON object per line (`\n`-terminated).
//! Request:  `{"id": 1, "method": "attach", "params": {...}}`
//! Response: `{"id": 1, "ok": true, "data": {...}}` or `{"id":1,"ok":false,"error":"..."}`
//! Event:    `{"event": "frame", "data": {...}}` (no `id` field)
//!
//! Methods (v0):
//!   ping            -> {"pong": true, "version": 1}
//!   session.list    -> {"sessions": [SessionInfo]}
//!   session.new     (NewSessionParams) -> NewSessionResult
//!   session.kill    (SessionRef) -> {}
//!   attach          (AttachParams) -> AttachResult  (registers the connection for frame/exit/bell events)
//!   detach          (SessionRef) -> {}
//!   input           (InputParams) -> {}
//!   resize          (ResizeParams) -> {"frame": Frame}
//!   snapshot        (SnapshotParams) -> Snapshot
//!   wait            (WaitParams) -> WaitResult
//!   signal          (SignalParams) -> {}
//! Events: "frame" (Frame), "exit" (ExitInfo), "bell" (SessionRef)

use serde::{Deserialize, Serialize};
use tadd_vt::{Color, Screen};

pub const PROTO_VERSION: u32 = 1;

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

/// Full screen image pushed to attached clients.
#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct Frame {
    pub session: String,
    pub cols: u16,
    pub rows: u16,
    /// [row, col]
    pub cursor: [u16; 2],
    pub cursor_visible: bool,
    pub title: String,
    pub alt: bool,
    pub app_cursor_keys: bool,
    pub bracketed_paste: bool,
    pub seq: u64,
    pub scrollback_len: u32,
    /// rows*cols cells, row-major
    pub cells: Vec<CellDto>,
}

impl Frame {
    pub fn from_screen(session: &str, s: &Screen, seq: u64) -> Self {
        let (cr, cc) = s.cursor();
        Frame {
            session: session.to_string(),
            cols: s.cols() as u16,
            rows: s.rows() as u16,
            cursor: [cr as u16, cc as u16],
            cursor_visible: s.cursor_visible(),
            title: s.title().to_string(),
            alt: s.alt_screen(),
            app_cursor_keys: s.app_cursor_keys(),
            bracketed_paste: s.bracketed_paste(),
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

// ---------------------------------------------------------------- params

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct SessionRef {
    pub session: String,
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
    pub cols: u16,
    pub rows: u16,
}

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct AttachResult {
    pub frame: Frame,
}

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct InputParams {
    pub session: String,
    /// Raw bytes to write to the PTY.
    pub data: Vec<u8>,
}

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct ResizeParams {
    pub session: String,
    pub cols: u16,
    pub rows: u16,
}

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct SnapshotParams {
    pub session: String,
    #[serde(default)]
    pub scrollback: bool,
}

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct WaitParams {
    pub session: String,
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
    /// "int" | "term" | "kill" | "hup"
    pub signal: String,
}

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct ExitInfo {
    pub session: String,
    pub code: i32,
}
