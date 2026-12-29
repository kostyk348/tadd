//! # tadd-vt
//!
//! VT parser + terminal screen for tadd.
//!
//! Public API is intentionally small: a daemon feeds PTY bytes into [`Screen::feed`],
//! reads the cell grid back for rendering, and takes pending reply bytes
//! (DA/DSR/…) via [`Screen::take_responses`].
//!
//! NOTE: this file is the API contract shared by `tadd-proto`, the daemon and
//! `tadterm`. Keep the signatures stable; implementation lives inside this crate.

pub mod attrs {
    /// Text attributes packed into `Cell::attrs`.
    pub const BOLD: u16 = 1 << 0;
    pub const DIM: u16 = 1 << 1;
    pub const ITALIC: u16 = 1 << 2;
    pub const UNDERLINE: u16 = 1 << 3;
    pub const BLINK: u16 = 1 << 4;
    pub const REVERSE: u16 = 1 << 5;
    pub const HIDDEN: u16 = 1 << 6;
    pub const STRIKETHROUGH: u16 = 1 << 7;
    /// First (left) cell of a double-width character.
    pub const WIDE: u16 = 1 << 8;
    /// Continuation (right) cell of a double-width character.
    pub const WIDE_CONT: u16 = 1 << 9;
    /// Underline style bits (only meaningful when `UNDERLINE` is set):
    /// 0 = single, 1 = double, 2 = curly, 3 = dotted, 4 = dashed (SGR 4:x).
    pub const UNDERLINE_STYLE_MASK: u16 = 0x7 << 10;
    pub fn underline_style(attrs: u16) -> u8 {
        ((attrs & UNDERLINE_STYLE_MASK) >> 10) as u8
    }
    pub fn with_underline_style(attrs: u16, style: u8) -> u16 {
        (attrs & !UNDERLINE_STYLE_MASK) | (((style as u16) & 0x7) << 10)
    }
}

use attrs::*;
use unicode_width::UnicodeWidthChar;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Color {
    Default,
    Indexed(u8),
    Rgb(u8, u8, u8),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cell {
    pub ch: char,
    pub fg: Color,
    pub bg: Color,
    pub attrs: u16,
}

impl Cell {
    pub fn blank() -> Self {
        Cell { ch: ' ', fg: Color::Default, bg: Color::Default, attrs: 0 }
    }
    pub fn is_blank(&self) -> bool {
        self.ch == ' ' && self.attrs & WIDE_CONT == 0
    }
}

impl Default for Cell {
    fn default() -> Self {
        Cell::blank()
    }
}

/// Maximum number of lines kept in `Screen::scrollback` (oldest are dropped).
pub const SCROLLBACK_CAP: usize = 5000;

/// Parser states (subset of the VT500 state machine).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum State {
    Ground,
    Escape,
    EscapeIntermediate,
    Csi,
    OscString,
    /// Saw ESC inside OSC: either `ESC \` (ST) terminates the OSC, or the OSC
    /// is aborted and a fresh escape sequence begins with the next byte.
    OscEsc,
    /// DCS / SOS / PM / APC payload: ignored until ST (ESC \).
    DcsIgnore,
    DcsEsc,
}

/// Last accepted OSC 52 clipboard set (`52;Pc;Pd`). `data` is the base64
/// payload exactly as received (opaque, not decoded), empty = clear.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Osc52Clip {
    pub target: String,
    pub data: String,
}

/// One OSC 133 shell-integration marker, e.g. `A` (prompt start), `B;cmd=ls`
/// (command start), `C` (output start), `D;0` (command finished) or `P;...`
/// (arbitrary property marker).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Osc133 {
    pub kind: char,
    pub payload: String,
}

/// Main-screen snapshot kept while the alternate screen is active (1049).
struct MainSaved {
    grid: Vec<Cell>,
    line_cont: Vec<bool>,
    cursor_row: usize,
    cursor_col: usize,
    pen_fg: Color,
    pen_bg: Color,
    pen_attrs: u16,
}

/// Terminal screen state for one pane.
/// One horizontal run of cells carrying an OSC 8 hyperlink on the visible screen.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HyperlinkSpan {
    pub row: usize,
    pub col: usize,
    pub len: usize,
    pub uri: String,
}

pub struct Screen {
    cols: usize,
    rows: usize,
    grid: Vec<Cell>,
    cursor_row: usize,
    cursor_col: usize,
    cursor_visible: bool,
    title: String,
    alt: bool,
    main_saved: Option<MainSaved>,
    saved_cursor: Option<(usize, usize, Cell)>, // DECSC: pos + current pen
    scroll_top: usize,
    scroll_bottom: usize,
    pen_fg: Color,
    pen_bg: Color,
    pen_attrs: u16,
    wrap_pending: bool,
    autowrap: bool,
    /// ANSI mode 4 (IRM): characters insert instead of overwriting.
    insert_mode: bool,
    app_cursor_keys: bool,
    bracketed_paste: bool,
    mouse_mode: u16,
    scrollback: Vec<Vec<Cell>>,
    /// Parallel to `scrollback`: true when a line is a soft-wrap continuation
    /// of the previous scrollback line.
    scrollback_cont: Vec<bool>,
    scrollback_cap: usize,
    responses: Vec<u8>,
    bell: bool,
    utf8_pending: Vec<u8>,
    // --- VT parser state (persists across feed() calls) ---
    state: State,
    esc_inter: Vec<u8>,
    csi_private: u8,
    csi_inter: Vec<u8>,
    csi_groups: Vec<Vec<u32>>,
    csi_cur: Vec<u32>,
    csi_val: u32,
    csi_param_seen: bool,
    /// No digit/colon seen since the last `;`/start: the parameter currently
    /// being built is empty. A trailing empty parameter (`CSI 31;m`) is
    /// dropped at final-byte time, like xterm/pkg/vt.
    csi_empty: bool,
    osc_buf: Vec<u8>,
    last_printed: Option<char>,
    cwd: Option<String>,
    last_osc133: Option<String>,
    osc133_events: Vec<Osc133>,
    sync_output: bool,
    /// DECOM (mode 6): cursor addressing is relative to scroll region.
    origin_mode: bool,
    /// OSC 1 icon title (window title lives in `title`).
    icon_title: String,
    /// Custom tab stops (HTS/TBC); default every 8 columns.
    tab_stops: Vec<bool>,
    cursor_shape: u8,
    kitty_flags: u16,
    /// Kitty keyboard protocol flag stack (`CSI > flags u` / `CSI < N u`).
    kitty_stack: Vec<u16>,
    /// OSC 8 hyperlink URI table (0-based; stored id in `link_grid` is index+1).
    link_uris: Vec<String>,
    /// Per-cell hyperlink id (0 = none) parallel to `grid`.
    link_grid: Vec<u32>,
    /// Parallel to `grid` rows: true when the row is a soft-wrap continuation
    /// of the row above (autowrap at the last column, not an explicit CR/LF).
    line_cont: Vec<bool>,
    /// Currently open OSC 8 hyperlink id (0 = none).
    cur_link: u32,
    /// Last accepted OSC 52 clipboard set (`None` until the pane sets one).
    osc52: Option<Osc52Clip>,
    /// Monotonic counter of accepted OSC 52 sets (never bumped by queries or
    /// malformed input; reset to 0 by RIS).
    osc52_seq: u64,
}

impl Screen {
    /// Create a new screen filled with blanks.
    pub fn new(cols: usize, rows: usize) -> Self {
        let cols = cols.max(1);
        let rows = rows.max(1);
        Screen {
            cols,
            rows,
            grid: vec![Cell::blank(); cols * rows],
            cursor_row: 0,
            cursor_col: 0,
            cursor_visible: true,
            title: String::new(),
            alt: false,
            main_saved: None,
            saved_cursor: None,
            scroll_top: 0,
            scroll_bottom: rows - 1,
            pen_fg: Color::Default,
            pen_bg: Color::Default,
            pen_attrs: 0,
            wrap_pending: false,
            autowrap: true,
            insert_mode: false,
            app_cursor_keys: false,
            bracketed_paste: false,
            mouse_mode: 0,
            scrollback: Vec::new(),
            scrollback_cont: Vec::new(),
            scrollback_cap: SCROLLBACK_CAP,
            responses: Vec::new(),
            bell: false,
            utf8_pending: Vec::new(),
            state: State::Ground,
            esc_inter: Vec::new(),
            csi_private: 0,
            csi_inter: Vec::new(),
            csi_groups: Vec::new(),
            csi_cur: Vec::new(),
            csi_val: 0,
            csi_param_seen: false,
            csi_empty: true,
            osc_buf: Vec::new(),
            last_printed: None,
            cwd: None,
            last_osc133: None,
            osc133_events: Vec::new(),
            sync_output: false,
            origin_mode: false,
            icon_title: String::new(),
            tab_stops: default_tabs(cols),
            cursor_shape: 0,
            kitty_flags: 0,
            kitty_stack: Vec::new(),
            link_uris: Vec::new(),
            link_grid: vec![0; cols * rows],
            line_cont: vec![false; rows],
            cur_link: 0,
            osc52: None,
            osc52_seq: 0,
        }
    }

    /// Feed raw bytes from the PTY. Must be tolerant of arbitrary splits
    /// (a UTF-8 sequence or an escape sequence may continue in the next call).
    pub fn feed(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.advance(b);
        }
    }

    // ---------------------------------------------------------------------
    // Parser state machine
    // ---------------------------------------------------------------------

    fn advance(&mut self, b: u8) {
        match self.state {
            State::Ground => self.ground(b),
            State::Escape | State::EscapeIntermediate => self.escape(b),
            State::Csi => self.csi(b),
            State::OscString => self.osc(b),
            State::OscEsc => self.osc_esc(b),
            State::DcsIgnore => {
                if b == 0x1b {
                    self.state = State::DcsEsc;
                } else if b == 0x18 || b == 0x1a {
                    self.state = State::Ground;
                }
            }
            State::DcsEsc => {
                if b == b'\\' {
                    self.state = State::Ground;
                } else if b == 0x1b {
                    // stay
                } else {
                    self.state = State::DcsIgnore;
                }
            }
        }
    }

    fn ground(&mut self, b: u8) {
        match b {
            0x00..=0x17 | 0x19 | 0x1c..=0x1f => {
                if !self.utf8_pending.is_empty() {
                    self.flush_utf8_pending();
                }
                self.execute_c0(b);
            }
            0x18 | 0x1a => {
                self.utf8_pending.clear();
            }
            0x1b => {
                if !self.utf8_pending.is_empty() {
                    self.flush_utf8_pending();
                }
                self.enter_escape();
            }
            0x20..=0x7e => {
                if !self.utf8_pending.is_empty() {
                    self.flush_utf8_pending();
                }
                self.put_char(b as char);
            }
            0x7f => {}
            0x80..=0xff => self.utf8_push(b),
        }
    }

    fn enter_escape(&mut self) {
        self.state = State::Escape;
        self.esc_inter.clear();
        self.csi_clear();
    }

    fn escape(&mut self, b: u8) {
        match b {
            0x18 | 0x1a => {
                self.esc_inter.clear();
                self.state = State::Ground;
            }
            0x1b => {
                // Restart escape sequence.
                self.esc_inter.clear();
                self.state = State::Escape;
            }
            0x00..=0x17 | 0x19 | 0x1c..=0x1f => {
                self.execute_c0(b);
            }
            0x20..=0x2f => {
                if self.esc_inter.len() < 8 {
                    self.esc_inter.push(b);
                }
                self.state = State::EscapeIntermediate;
            }
            0x30..=0x7e => {
                let inter = std::mem::take(&mut self.esc_inter);
                self.state = State::Ground;
                self.dispatch_esc(b, &inter);
            }
            0x7f => {}
            0x80..=0xff => {}
        }
    }

    fn dispatch_esc(&mut self, final_b: u8, inter: &[u8]) {
        if !inter.is_empty() {
            // Charset designators, DECALN and friends: ignore.
            return;
        }
        match final_b {
            b'7' => self.save_cursor(),
            b'8' => self.restore_cursor(),
            b'D' => self.line_feed(),
            b'E' => {
                self.cursor_col = 0;
                self.line_feed();
            }
            b'M' => self.reverse_index(),
            b'H' => {
                if self.cursor_col < self.tab_stops.len() {
                    self.tab_stops[self.cursor_col] = true;
                }
            }
            b'c' => self.reset(),
            b'\\' => {}
            b'=' | b'>' => {} // keypad modes ignored
            b'[' => {
                self.state = State::Csi;
                self.csi_clear();
            }
            b']' => {
                self.state = State::OscString;
                self.osc_buf.clear();
            }
            b'P' | b'X' | b'^' | b'_' => {
                // DCS / SOS / PM / APC: ignore payload until ST.
                self.state = State::DcsIgnore;
            }
            _ => {}
        }
    }

    fn csi(&mut self, b: u8) {
        match b {
            0x18 | 0x1a => {
                self.state = State::Ground;
                self.csi_clear();
            }
            0x1b => self.enter_escape(),
            0x00..=0x17 | 0x19 | 0x1c..=0x1f => {
                self.execute_c0(b);
            }
            0x20..=0x2f => {
                if self.csi_inter.len() < 8 {
                    self.csi_inter.push(b);
                }
            }
            0x30..=0x39 => {
                if self.csi_inter.is_empty() {
                    self.csi_param_seen = true;
                    self.csi_empty = false;
                    self.csi_val = self
                        .csi_val
                        .saturating_mul(10)
                        .saturating_add((b - b'0') as u32);
                }
            }
            0x3a => {
                if self.csi_inter.is_empty() {
                    self.csi_param_seen = true;
                    self.csi_empty = false;
                    self.csi_push_val();
                }
            }
            0x3b => {
                if self.csi_inter.is_empty() {
                    self.csi_param_seen = true;
                    self.csi_push_val();
                    let group = std::mem::take(&mut self.csi_cur);
                    if self.csi_groups.len() < 64 {
                        self.csi_groups.push(group);
                    }
                    self.csi_val = 0;
                    self.csi_empty = true;
                }
            }
            0x3c..=0x3f => {
                if self.csi_inter.is_empty() && !self.csi_param_seen && self.csi_private == 0 {
                    self.csi_private = b;
                }
            }
            0x40..=0x7e => {
                self.state = State::Ground;
                let (private, inter, groups) = self.take_csi();
                self.apply_csi(b, private, &inter, &groups);
            }
            0x7f => {}
            _ => {}
        }
    }

    fn csi_push_val(&mut self) {
        if self.csi_cur.len() < 8 {
            self.csi_cur.push(self.csi_val);
        }
        self.csi_val = 0;
    }

    fn take_csi(&mut self) -> (u8, Vec<u8>, Vec<Vec<u32>>) {
        if self.csi_param_seen && !self.csi_empty {
            // A trailing empty parameter (`CSI 31;m`, `CSI 31;;m`) is not a
            // parameter at all: xterm/pkg/vt ignore it instead of turning it
            // into a 0 (which would reset SGR). Empty parameters before a
            // following separator still become 0.
            self.csi_push_val();
            let group = std::mem::take(&mut self.csi_cur);
            if self.csi_groups.len() < 64 {
                self.csi_groups.push(group);
            }
        }
        let private = self.csi_private;
        let inter = std::mem::take(&mut self.csi_inter);
        let groups = std::mem::take(&mut self.csi_groups);
        self.csi_private = 0;
        self.csi_val = 0;
        self.csi_param_seen = false;
        self.csi_empty = true;
        self.csi_cur.clear();
        (private, inter, groups)
    }

    fn csi_clear(&mut self) {
        self.csi_private = 0;
        self.csi_inter.clear();
        self.csi_groups.clear();
        self.csi_cur.clear();
        self.csi_val = 0;
        self.csi_param_seen = false;
        self.csi_empty = true;
    }

    fn osc(&mut self, b: u8) {
        match b {
            0x07 => self.finish_osc(),
            0x1b => self.state = State::OscEsc,
            0x18 | 0x1a => {
                self.osc_buf.clear();
                self.state = State::Ground;
            }
            0x00..=0x1f => {}
            0x20..=0x7e | 0x80..=0xff => {
                if self.osc_buf.len() < 8192 {
                    self.osc_buf.push(b);
                }
            }
            0x7f => {}
        }
    }

    fn osc_esc(&mut self, b: u8) {
        match b {
            b'\\' => self.finish_osc(),
            0x1b => {} // stay, still waiting for `\`
            _ => {
                // ESC not followed by `\`: abort the OSC and start a new
                // escape sequence at this byte.
                self.osc_buf.clear();
                self.state = State::Escape;
                self.esc_inter.clear();
                self.escape(b);
            }
        }
    }

    fn finish_osc(&mut self) {
        let buf = std::mem::take(&mut self.osc_buf);
        self.state = State::Ground;
        let s = String::from_utf8_lossy(&buf).into_owned();
        self.dispatch_osc(&s);
    }

    fn dispatch_osc(&mut self, s: &str) {
        let (code, rest) = match s.find(';') {
            Some(i) => (&s[..i], &s[i + 1..]),
            None => (s, ""),
        };
        match code {
            "0" | "2" => self.title = rest.to_string(),
            "1" => self.icon_title = rest.to_string(),
            "7" => self.cwd = Some(parse_osc7(rest)),
            "8" => self.apply_osc8(rest),
            "52" => self.apply_osc52(rest),
            "133" => {
                self.last_osc133 = Some(rest.to_string());
                self.push_osc133(rest);
            }
            _ => {}
        }
    }

    /// OSC 8: `params;URI`. An empty URI closes the current hyperlink.
    fn apply_osc8(&mut self, rest: &str) {
        let (params, uri) = match rest.split_once(';') {
            Some((a, b)) => (a, b),
            None => return,
        };
        let _ = params; // id=... etc. are accepted but not acted on
        if uri.is_empty() {
            self.cur_link = 0;
            return;
        }
        if self.link_uris.len() >= 4096 {
            // Drop the table and all existing links rather than grow forever.
            self.link_uris.clear();
            for slot in self.link_grid.iter_mut() {
                *slot = 0;
            }
        }
        let id = match self.link_uris.iter().position(|u| u == uri) {
            Some(i) => (i + 1) as u32,
            None => {
                if self.link_uris.len() >= u32::MAX as usize - 1 {
                    self.cur_link = 0;
                    return;
                }
                self.link_uris.push(uri.to_string());
                self.link_uris.len() as u32
            }
        };
        self.cur_link = id;
    }

    /// OSC 52: `Pc;Pd`. Only targets `c` (clipboard) and `p` (primary) are
    /// accepted; `Pd` is base64 kept verbatim (empty = clear). The query form
    /// (`Pd` = `?`) is ignored without storing anything or sending a reply;
    /// other targets and malformed / non-base64 payloads leave the previous
    /// `osc52` untouched (secure by default).
    fn apply_osc52(&mut self, rest: &str) {
        let (pc, data) = match rest.split_once(';') {
            Some(parts) => parts,
            None => return,
        };
        if pc != "c" && pc != "p" {
            return;
        }
        if data == "?" {
            return;
        }
        if !is_base64_payload(data) {
            return;
        }
        self.osc52 = Some(Osc52Clip { target: pc.to_string(), data: data.to_string() });
        self.osc52_seq = self.osc52_seq.saturating_add(1);
    }

    /// All OSC 8 hyperlink runs on the visible screen, row-major: consecutive cells
    /// carrying the same open link are merged into one span.
    pub fn hyperlink_spans(&self) -> Vec<HyperlinkSpan> {
        let mut out = Vec::new();
        for row in 0..self.rows {
            let mut col = 0;
            while col < self.cols {
                let id = self.link_grid[row * self.cols + col];
                if id == 0 {
                    col += 1;
                    continue;
                }
                let start = col;
                while col < self.cols && self.link_grid[row * self.cols + col] == id {
                    col += 1;
                }
                if let Some(uri) = self.link_uris.get((id - 1) as usize) {
                    out.push(HyperlinkSpan { row, col: start, len: col - start, uri: uri.clone() });
                }
            }
        }
        out
    }

    /// URI of the OSC 8 hyperlink covering `(row, col)`, if any.
    pub fn hyperlink_at(&self, row: usize, col: usize) -> Option<&str> {
        if row >= self.rows || col >= self.cols {
            return None;
        }
        let id = self.link_grid[row * self.cols + col];
        if id == 0 {
            return None;
        }
        self.link_uris.get((id - 1) as usize).map(|s| s.as_str())
    }

    /// Record one OSC 133 marker. Unknown kinds are ignored; the screen is
    /// never touched by markers.
    fn push_osc133(&mut self, rest: &str) {
        let mut chars = rest.chars();
        let kind = match chars.next() {
            Some(c) => c,
            None => return,
        };
        if !matches!(kind, 'A' | 'B' | 'C' | 'D' | 'P') {
            return;
        }
        let tail = &rest[kind.len_utf8()..];
        let payload = tail.strip_prefix(';').unwrap_or(tail).to_string();
        if self.osc133_events.len() >= 256 {
            self.osc133_events.drain(0..64);
        }
        self.osc133_events.push(Osc133 { kind, payload });
    }

    // ---------------------------------------------------------------------
    // C0 controls
    // ---------------------------------------------------------------------

    fn execute_c0(&mut self, b: u8) {
        match b {
            0x07 => self.bell = true,
            0x08 => {
                self.cursor_col = self.cursor_col.saturating_sub(1);
                self.wrap_pending = false;
            }
            0x09 => {
                let mut c = self.cursor_col + 1;
                while c < self.cols && !self.tab_stops.get(c).copied().unwrap_or(false) {
                    c += 1;
                }
                self.cursor_col = c.min(self.cols - 1);
                self.wrap_pending = false;
            }
            0x0a | 0x0b | 0x0c => self.line_feed(),
            0x0d => {
                self.cursor_col = 0;
                self.wrap_pending = false;
            }
            _ => {} // NUL, SO, SI and other C0: ignored
        }
    }

    // ---------------------------------------------------------------------
    // UTF-8 decoding (tolerant of splits and invalid bytes)
    // ---------------------------------------------------------------------

    fn utf8_push(&mut self, b: u8) {
        if self.utf8_pending.is_empty() {
            match b {
                0xc2..=0xdf | 0xe0..=0xef | 0xf0..=0xf4 => self.utf8_pending.push(b),
                _ => self.put_char('\u{fffd}'),
            }
            return;
        }
        let need = match self.utf8_pending[0] {
            0xc2..=0xdf => 2,
            0xe0..=0xef => 3,
            0xf0..=0xf4 => 4,
            _ => 1,
        };
        if !(0x80..=0xbf).contains(&b) {
            // Invalid continuation byte: emit replacement for pending bytes,
            // then reprocess this byte as a new sequence start.
            self.utf8_pending.clear();
            self.put_char('\u{fffd}');
            self.utf8_push(b);
            return;
        }
        self.utf8_pending.push(b);
        if self.utf8_pending.len() >= need {
            let bytes = std::mem::take(&mut self.utf8_pending);
            match std::str::from_utf8(&bytes) {
                Ok(s) => {
                    for c in s.chars() {
                        self.put_char(c);
                    }
                }
                Err(_) => {
                    self.put_char('\u{fffd}');
                }
            }
        }
    }

    fn flush_utf8_pending(&mut self) {
        if !self.utf8_pending.is_empty() {
            self.utf8_pending.clear();
            self.put_char('\u{fffd}');
        }
    }

    // ---------------------------------------------------------------------
    // Screen primitives
    // ---------------------------------------------------------------------

    fn line_feed(&mut self) {
        self.wrap_pending = false;
        if self.cursor_row == self.scroll_bottom {
            self.scroll_up_region(1);
        } else if self.cursor_row + 1 < self.rows {
            self.cursor_row += 1;
        }
    }

    fn reverse_index(&mut self) {
        self.wrap_pending = false;
        if self.cursor_row == self.scroll_top {
            self.scroll_down_region(1);
        } else if self.cursor_row > 0 {
            self.cursor_row -= 1;
        }
    }

    /// Blank cell used by erasures (BCE): current background, default fg, no attrs.
    fn erased_cell(&self) -> Cell {
        Cell {
            ch: ' ',
            fg: Color::Default,
            bg: self.pen_bg,
            attrs: 0,
        }
    }

    /// Clear a cell, also blanking the partner cell of a wide character (BCE).
    fn blank_cell(&mut self, row: usize, col: usize) {
        if row >= self.rows || col >= self.cols {
            return;
        }
        self.break_wide_at(row, col);
        let idx = row * self.cols + col;
        self.grid[idx] = self.erased_cell();
        self.link_grid[idx] = 0;
    }

    /// If `(row, col)` is half of a wide character, blank the other half.
    fn break_wide_at(&mut self, row: usize, col: usize) {
        if row >= self.rows || col >= self.cols {
            return;
        }
        let idx = row * self.cols + col;
        let attrs = self.grid[idx].attrs;
        if attrs & WIDE != 0 && col + 1 < self.cols {
            self.grid[idx + 1] = self.erased_cell();
            self.link_grid[idx + 1] = 0;
        } else if attrs & WIDE_CONT != 0 && col > 0 {
            self.grid[idx - 1] = self.erased_cell();
            self.link_grid[idx - 1] = 0;
        }
    }

    fn put_char(&mut self, c: char) {
        if self.wrap_pending {
            if self.autowrap {
                self.line_feed();
                self.cursor_col = 0;
                self.set_line_cont(self.cursor_row, true);
            } else {
                self.wrap_pending = false;
            }
        }
        self.last_printed = Some(c);
        let w = c.width().unwrap_or(0);
        if w == 0 {
            // Combining / zero-width characters are ignored in v0.
            return;
        }
        let width = if w >= 2 && self.cols >= 2 { 2 } else { 1 };
        if self.insert_mode {
            self.insert_chars(width);
        }

        if self.cursor_col + width > self.cols {
            if self.autowrap {
                self.line_feed();
                self.cursor_col = 0;
                self.set_line_cont(self.cursor_row, true);
            } else {
                if width == 2 {
                    let r = self.cursor_row;
                    let cidx = self.cursor_col;
                    self.blank_cell(r, cidx);
                }
                return;
            }
        }

        let row = self.cursor_row;
        let col = self.cursor_col;
        self.break_wide_at(row, col);
        if width == 2 {
            self.break_wide_at(row, col + 1);
            self.grid[row * self.cols + col] = Cell {
                ch: c,
                fg: self.pen_fg,
                bg: self.pen_bg,
                attrs: self.pen_attrs | WIDE,
            };
            self.grid[row * self.cols + col + 1] = Cell {
                ch: ' ',
                fg: self.pen_fg,
                bg: self.pen_bg,
                attrs: self.pen_attrs | WIDE_CONT,
            };
            self.link_grid[row * self.cols + col] = self.cur_link;
            self.link_grid[row * self.cols + col + 1] = self.cur_link;
        } else {
            self.grid[row * self.cols + col] = Cell {
                ch: c,
                fg: self.pen_fg,
                bg: self.pen_bg,
                attrs: self.pen_attrs,
            };
            self.link_grid[row * self.cols + col] = self.cur_link;
        }

        let new_col = col + width;
        if new_col >= self.cols {
            self.cursor_col = self.cols - 1;
            // xterm/pkg/vt set the pending-wrap flag when a character lands
            // in the last column, even with DECAWM off: the flag survives
            // until the next print (which overwrites the last column while
            // autowrap is off) or until DECAWM is turned back on.
            self.wrap_pending = true;
        } else {
            self.cursor_col = new_col;
            self.wrap_pending = false;
        }
    }

    fn scroll_up_region(&mut self, n: usize) {
        let top = self.scroll_top.min(self.rows - 1);
        let bottom = self.scroll_bottom.min(self.rows - 1);
        if top > bottom {
            return;
        }
        let height = bottom - top + 1;
        let n = n.min(height);
        if n == 0 {
            return;
        }
        for _ in 0..n {
            let line: Vec<Cell> =
                self.grid[top * self.cols..(top + 1) * self.cols].to_vec();
            let cont = self.line_cont.get(top).copied().unwrap_or(false);
            if !self.alt && top == 0 {
                self.push_scrollback(line, cont);
            }
            for r in top..bottom {
                let src = (r + 1) * self.cols;
                let dst = r * self.cols;
                for c in 0..self.cols {
                    self.grid[dst + c] = self.grid[src + c];
                    self.link_grid[dst + c] = self.link_grid[src + c];
                }
                self.line_cont[r] = self.line_cont[r + 1];
            }
            for c in 0..self.cols {
                self.grid[bottom * self.cols + c] = self.erased_cell();
                self.link_grid[bottom * self.cols + c] = 0;
            }
            self.line_cont[bottom] = false;
        }
    }

    /// Push one line into the scrollback together with its continuation flag,
    /// dropping the oldest lines past `scrollback_cap`.
    fn push_scrollback(&mut self, line: Vec<Cell>, cont: bool) {
        self.scrollback.push(line);
        self.scrollback_cont.push(cont);
        if self.scrollback.len() > self.scrollback_cap {
            let drop = self.scrollback.len() - self.scrollback_cap;
            self.scrollback.drain(0..drop);
            self.scrollback_cont.drain(0..drop);
        }
    }

    fn scroll_down_region(&mut self, n: usize) {
        let top = self.scroll_top.min(self.rows - 1);
        let bottom = self.scroll_bottom.min(self.rows - 1);
        if top > bottom {
            return;
        }
        let height = bottom - top + 1;
        let n = n.min(height);
        if n == 0 {
            return;
        }
        for _ in 0..n {
            for r in (top + 1..=bottom).rev() {
                let src = (r - 1) * self.cols;
                let dst = r * self.cols;
                for c in 0..self.cols {
                    self.grid[dst + c] = self.grid[src + c];
                    self.link_grid[dst + c] = self.link_grid[src + c];
                }
                self.line_cont[r] = self.line_cont[r - 1];
            }
            for c in 0..self.cols {
                self.grid[top * self.cols + c] = self.erased_cell();
                self.link_grid[top * self.cols + c] = 0;
            }
            self.line_cont[top] = false;
        }
    }

    fn save_cursor(&mut self) {
        self.saved_cursor = Some((
            self.cursor_row,
            self.cursor_col,
            Cell {
                ch: ' ',
                fg: self.pen_fg,
                bg: self.pen_bg,
                attrs: self.pen_attrs,
            },
        ));
    }

    fn restore_cursor(&mut self) {
        if let Some((r, c, cell)) = self.saved_cursor {
            self.cursor_row = r.min(self.rows - 1);
            self.cursor_col = c.min(self.cols - 1);
            self.pen_fg = cell.fg;
            self.pen_bg = cell.bg;
            self.pen_attrs = cell.attrs & !(WIDE | WIDE_CONT);
            self.wrap_pending = false;
        }
    }

    fn set_alt(&mut self, on: bool, save_cursor: bool, clear_on_exit: bool) {
        if on {
            if self.alt {
                return;
            }
            self.main_saved = Some(MainSaved {
                grid: self.grid.clone(),
                line_cont: self.line_cont.clone(),
                cursor_row: if save_cursor { self.cursor_row } else { usize::MAX },
                cursor_col: if save_cursor { self.cursor_col } else { usize::MAX },
                pen_fg: self.pen_fg,
                pen_bg: self.pen_bg,
                pen_attrs: self.pen_attrs,
            });
            self.grid = vec![Cell::blank(); self.cols * self.rows];
            self.link_grid = vec![0; self.cols * self.rows];
            self.line_cont = vec![false; self.rows];
            self.alt = true;
            self.scroll_top = 0;
            self.scroll_bottom = self.rows - 1;
            self.wrap_pending = false;
            self.cursor_row = self.cursor_row.min(self.rows - 1);
            self.cursor_col = self.cursor_col.min(self.cols - 1);
        } else if self.alt {
            let mut restore_cursor = false;
            let mut pen = None;
            if let Some(saved) = self.main_saved.take() {
                self.grid = saved.grid;
                self.line_cont = if saved.line_cont.len() == self.rows {
                    saved.line_cont
                } else {
                    vec![false; self.rows]
                };
                if saved.cursor_row != usize::MAX && saved.cursor_col != usize::MAX {
                    self.cursor_row = saved.cursor_row.min(self.rows - 1);
                    self.cursor_col = saved.cursor_col.min(self.cols - 1);
                    pen = Some((saved.pen_fg, saved.pen_bg, saved.pen_attrs));
                    restore_cursor = true;
                }
            } else {
                self.grid = vec![Cell::blank(); self.cols * self.rows];
                self.line_cont = vec![false; self.rows];
            }
            if let Some((fg, bg, at)) = pen {
                self.pen_fg = fg;
                self.pen_bg = bg;
                self.pen_attrs = at;
            }
            let _ = (restore_cursor, clear_on_exit);
            self.link_grid = vec![0; self.cols * self.rows];
            self.cur_link = 0;
            self.alt = false;
            self.scroll_top = 0;
            self.scroll_bottom = self.rows - 1;
            self.wrap_pending = false;
        }
    }

    fn pen_reset(&mut self) {
        self.pen_fg = Color::Default;
        self.pen_bg = Color::Default;
        self.pen_attrs = 0;
    }

    // ---------------------------------------------------------------------
    // CSI dispatch
    // ---------------------------------------------------------------------

    fn apply_csi(&mut self, final_b: u8, private: u8, inter: &[u8], groups: &[Vec<u32>]) {
        let p = |i: usize| -> u32 {
            groups
                .get(i)
                .and_then(|g| g.first())
                .copied()
                .unwrap_or(0)
        };
        let p1 = |i: usize| -> usize {
            let v = p(i);
            if v == 0 {
                1
            } else {
                v as usize
            }
        };

        if !inter.is_empty() {
            // DECSCUSR: CSI Ps SP q
            if inter == b" " && final_b == b'q' {
                let v = p(0);
                self.cursor_shape = if v <= 6 { v as u8 } else { 0 };
                return;
            }
            // DECSTR (soft reset): CSI ! p
            if inter == b"!" && final_b == b'p' {
                self.soft_reset();
                return;
            }
            // e.g. DECRQM and other private requests are ignored.
            return;
        }

        match private {
            b'>' => {
                if final_b == b'c' {
                    // DA2: aligned with pkg/vt/xterm (VT220-class terminal id).
                    self.responses.extend_from_slice(b"\x1b[>1;10;0c");
                } else if final_b == b'u' {
                    // Kitty keyboard protocol: push flags and set them.
                    let flags = p(0).min(u16::MAX as u32) as u16;
                    if self.kitty_stack.len() < 64 {
                        self.kitty_stack.push(self.kitty_flags);
                    }
                    self.kitty_flags = flags;
                }
                return;
            }
            b'<' => {
                if final_b == b'u' {
                    // Kitty keyboard protocol: pop N entries (default 1).
                    let n = p(0).max(1) as usize;
                    for _ in 0..n {
                        match self.kitty_stack.pop() {
                            Some(f) => self.kitty_flags = f,
                            None => {
                                self.kitty_flags = 0;
                                break;
                            }
                        }
                    }
                }
                return;
            }
            b'=' => {
                if final_b == b'u' {
                    // Kitty keyboard protocol: CSI = flags ; mode u
                    // mode 1 = set, 2 = add (OR), 3 = remove (AND NOT); default 1.
                    let flags = p(0).min(u16::MAX as u32) as u16;
                    let mode = match groups.get(1).and_then(|g| g.first()).copied() {
                        Some(m) if m != 0 => m,
                        _ => 1,
                    };
                    match mode {
                        1 => self.kitty_flags = flags,
                        2 => self.kitty_flags |= flags,
                        3 => self.kitty_flags &= !flags,
                        _ => {}
                    }
                }
                return;
            }
            b'?' => {
                match final_b {
                    b'h' => {
                        for g in groups {
                            if let Some(&m) = g.first() {
                                self.apply_dec_mode(m, true);
                            }
                        }
                    }
                    b'l' => {
                        for g in groups {
                            if let Some(&m) = g.first() {
                                self.apply_dec_mode(m, false);
                            }
                        }
                    }
                    b'J' => self.erase_display(p(0)),
                    b'K' => self.erase_line(p(0)),
                    b'u' => {
                        // Kitty keyboard protocol query.
                        let s = format!("\x1b[?{}u", self.kitty_flags);
                        self.responses.extend_from_slice(s.as_bytes());
                    }
                    _ => {}
                }
                return;
            }
            _ => {}
        }

        match final_b {
            b'A' => {
                let n = p1(0);
                let mut row = self.cursor_row.saturating_sub(n);
                if self.cursor_row >= self.scroll_top && row < self.scroll_top {
                    row = self.scroll_top;
                }
                self.cursor_row = row;
                self.wrap_pending = false;
            }
            b'B' => {
                let n = p1(0);
                let floor = if self.cursor_row <= self.scroll_bottom {
                    self.scroll_bottom
                } else {
                    self.rows - 1
                };
                self.cursor_row = self.cursor_row.saturating_add(n).min(floor);
                self.wrap_pending = false;
            }
            b'C' => {
                let n = p1(0);
                self.cursor_col = self.cursor_col.saturating_add(n).min(self.cols - 1);
                self.wrap_pending = false;
            }
            b'D' => {
                let n = p1(0);
                self.cursor_col = self.cursor_col.saturating_sub(n);
                self.wrap_pending = false;
            }
            b'E' => {
                let n = p1(0);
                let floor = if self.cursor_row <= self.scroll_bottom {
                    self.scroll_bottom
                } else {
                    self.rows - 1
                };
                self.cursor_row = self.cursor_row.saturating_add(n).min(floor);
                self.cursor_col = 0;
                self.wrap_pending = false;
            }
            b'F' => {
                let n = p1(0);
                let mut row = self.cursor_row.saturating_sub(n);
                if self.cursor_row >= self.scroll_top && row < self.scroll_top {
                    row = self.scroll_top;
                }
                self.cursor_row = row;
                self.cursor_col = 0;
                self.wrap_pending = false;
            }
            b'G' | b'`' => {
                self.cursor_col = (p1(0) - 1).min(self.cols - 1);
                self.wrap_pending = false;
            }
            b'd' => {
                let mut row = p1(0) - 1;
                let maxr = if self.origin_mode {
                    row += self.scroll_top;
                    self.scroll_bottom
                } else {
                    self.rows - 1
                };
                self.cursor_row = row.min(maxr);
                self.wrap_pending = false;
            }
            b'H' | b'f' => {
                let mut row = p1(0) - 1;
                let maxr = if self.origin_mode {
                    row += self.scroll_top;
                    self.scroll_bottom
                } else {
                    self.rows - 1
                };
                self.cursor_row = row.min(maxr);
                self.cursor_col = (p1(1) - 1).min(self.cols - 1);
                self.wrap_pending = false;
            }
            b'J' => self.erase_display(p(0)),
            b'K' => self.erase_line(p(0)),
            b'X' => {
                let n = p1(0);
                let row = self.cursor_row;
                let end = (self.cursor_col + n).min(self.cols);
                for c in self.cursor_col..end {
                    self.blank_cell(row, c);
                }
                self.wrap_pending = false;
            }
            b'@' => self.insert_chars(p1(0)),
            b'P' => self.delete_chars(p1(0)),
            b'L' => self.insert_lines(p1(0)),
            b'M' => self.delete_lines(p1(0)),
            b'S' => self.scroll_up_region(p1(0)),
            b'T' => self.scroll_down_region(p1(0)),
            b'b' => {
                if let Some(c) = self.last_printed {
                    let mut n = p1(0);
                    // pkg/vt clamp: at most 2*rows*cols repetitions, stepping
                    // down by whole rows (cols) so the count stays aligned to
                    // the row grid. Matches `rep_many_clamps` in sanguis.
                    let cap = self.cols.saturating_mul(self.rows).saturating_mul(2);
                    if cap > 0 && n > cap {
                        let over = n - cap;
                        let steps = (over + self.cols - 1) / self.cols;
                        n = n.saturating_sub(steps.saturating_mul(self.cols));
                    }
                    for _ in 0..n {
                        self.put_char(c);
                    }
                }
            }
            b'm' => self.apply_sgr(groups),
            b'r' => {
                let top = p1(0).saturating_sub(1);
                let bottom = {
                    let v = p(1);
                    if v == 0 {
                        self.rows - 1
                    } else {
                        (v as usize).saturating_sub(1).min(self.rows - 1)
                    }
                };
                if top < bottom {
                    self.scroll_top = top;
                    self.scroll_bottom = bottom;
                    self.cursor_row = if self.origin_mode { top } else { 0 };
                    self.cursor_col = 0;
                    self.wrap_pending = false;
                }
            }
            b's' => self.save_cursor(),
            b'u' => self.restore_cursor(),
            b'n' => {
                match p(0) {
                    5 => self.responses.extend_from_slice(b"\x1b[0n"),
                    6 => {
                        let row = self.cursor_row + 1;
                        let col = self.cursor_col + 1;
                        let s = format!("\x1b[{};{}R", row, col);
                        self.responses.extend_from_slice(s.as_bytes());
                    }
                    _ => {}
                }
            }
            b'c' => {
                // DA1: pkg/vt/xterm VT220 + ANSI color.
                self.responses
                    .extend_from_slice(b"\x1b[?62;22c");
            }
            b'g' => {
                // TBC (ECMA-48/xterm): 0 = clear the tab stop at the cursor,
                // 3 = clear all tab stops.
                match p(0) {
                    0 => {
                        if self.cursor_col < self.tab_stops.len() {
                            self.tab_stops[self.cursor_col] = false;
                        }
                    }
                    3 => {
                        for t in self.tab_stops.iter_mut() {
                            *t = false;
                        }
                    }
                    _ => {}
                }
            }
            b'h' => {
                for g in groups {
                    if g.first().copied() == Some(4) {
                        self.insert_mode = true;
                    }
                }
            }
            b'l' => {
                for g in groups {
                    if g.first().copied() == Some(4) {
                        self.insert_mode = false;
                    }
                }
            }
            // t (window ops), q (cursor style), g (TBC), p, etc: ignored.
            _ => {}
        }
    }

    /// DECSTR (soft reset): reset transient modes, cursor shape, kitty flags.
    fn soft_reset(&mut self) {
        self.cursor_visible = true;
        self.cursor_shape = 0;
        self.kitty_flags = 0;
        self.kitty_stack.clear();
        self.cur_link = 0;
        self.autowrap = true;
        self.insert_mode = false;
        self.app_cursor_keys = false;
        self.bracketed_paste = false;
        self.mouse_mode = 0;
        self.sync_output = false;
        self.origin_mode = false;
        self.scroll_top = 0;
        self.scroll_bottom = self.rows - 1;
        self.saved_cursor = None;
        self.pen_reset();
        self.wrap_pending = false;
    }

    fn apply_dec_mode(&mut self, mode: u32, on: bool) {
        match mode {
            1 => self.app_cursor_keys = on,
            7 => {
                // DECAWM. Toggling autowrap does not discard a pending wrap:
                // pkg/vt/xterm keep it set from when autowrap was off, so the
                // next print after `?7h` wraps to a new row.
                self.autowrap = on;
            }
            6 => {
                // DECOM: origin mode; cursor moves home within the margins.
                self.origin_mode = on;
                self.cursor_row = if on { self.scroll_top } else { 0 };
                self.cursor_col = 0;
                self.wrap_pending = false;
            }
            12 => {}
            25 => self.cursor_visible = on,
            47 => self.set_alt(on, false, false),
            1048 => {
                if on {
                    self.save_cursor();
                } else {
                    self.restore_cursor();
                }
            }
            1047 => self.set_alt(on, false, true),
            1049 => self.set_alt(on, true, false),
            1000 => set_bit(&mut self.mouse_mode, 1, on),
            1002 => set_bit(&mut self.mouse_mode, 2, on),
            1003 => set_bit(&mut self.mouse_mode, 4, on),
            1006 => set_bit(&mut self.mouse_mode, 8, on),
            2004 => self.bracketed_paste = on,
            2026 => self.sync_output = on,
            _ => {}
        }
    }

    fn erase_display(&mut self, mode: u32) {
        let row = self.cursor_row;
        let col = self.cursor_col;
        match mode {
            0 => {
                for c in col..self.cols {
                    self.blank_cell(row, c);
                }
                for r in row + 1..self.rows {
                    for c in 0..self.cols {
                        let idx = r * self.cols + c;
                        self.grid[idx] = self.erased_cell();
                        self.link_grid[idx] = 0;
                    }
                }
                // Row erased to end of line breaks the wrap link to the next
                // row; an erase starting at column 0 also blanks this row.
                if row + 1 < self.rows {
                    self.line_cont[row + 1] = false;
                }
                if col == 0 {
                    self.line_cont[row] = false;
                }
                for r in row + 1..self.rows {
                    self.line_cont[r] = false;
                }
            }
            1 => {
                for r in 0..row {
                    for c in 0..self.cols {
                        let idx = r * self.cols + c;
                        self.grid[idx] = self.erased_cell();
                        self.link_grid[idx] = 0;
                    }
                    self.line_cont[r] = false;
                }
                for c in 0..=col.min(self.cols - 1) {
                    self.blank_cell(row, c);
                }
                // The row above is blank now, so no line can continue it.
                self.line_cont[row] = false;
            }
            2 => {
                let ec = self.erased_cell();
                for c in self.grid.iter_mut() {
                    *c = ec;
                }
                for l in self.link_grid.iter_mut() {
                    *l = 0;
                }
                for f in self.line_cont.iter_mut() {
                    *f = false;
                }
            }
            3 => {
                // xterm/ECMA: ED 3 erases the saved lines (scrollback) only;
                // the visible screen is left alone.
                self.scrollback.clear();
                self.scrollback_cont.clear();
            }
            _ => {}
        }
        self.wrap_pending = false;
    }

    fn erase_line(&mut self, mode: u32) {
        let row = self.cursor_row;
        let col = self.cursor_col;
        match mode {
            0 => {
                for c in col..self.cols {
                    self.blank_cell(row, c);
                }
                // Erasing through the last column breaks the wrap link.
                if row + 1 < self.rows {
                    self.line_cont[row + 1] = false;
                }
            }
            1 => {
                for c in 0..=col.min(self.cols - 1) {
                    self.blank_cell(row, c);
                }
            }
            2 => {
                for c in 0..self.cols {
                    self.blank_cell(row, c);
                }
                self.line_cont[row] = false;
                if row + 1 < self.rows {
                    self.line_cont[row + 1] = false;
                }
            }
            _ => {}
        }
        self.wrap_pending = false;
    }

    fn insert_chars(&mut self, n: usize) {
        let row = self.cursor_row;
        let col = self.cursor_col;
        let n = n.min(self.cols - col);
        if n == 0 {
            return;
        }
        // Splitting only happens when the cursor sits on the continuation
        // half of a wide char; a wide char starting at `col` shifts whole.
        let here = row * self.cols + col;
        if self.grid[here].attrs & WIDE_CONT != 0 {
            self.break_wide_at(row, col);
            self.grid[here] = self.erased_cell();
            self.link_grid[here] = 0;
        }
        for c in (col + n..self.cols).rev() {
            let dst = row * self.cols + c;
            let src = dst - n;
            self.grid[dst] = self.grid[src];
            self.link_grid[dst] = self.link_grid[src];
        }
        for c in col..col + n {
            let idx = row * self.cols + c;
            self.grid[idx] = self.erased_cell();
            self.link_grid[idx] = 0;
        }
        // Drop orphaned wide halves at the row edges after the shift.
        let last = row * self.cols + self.cols - 1;
        if self.grid[last].attrs & WIDE != 0 {
            self.grid[last] = self.erased_cell();
            self.link_grid[last] = 0;
        }
        let first = row * self.cols;
        if self.grid[first].attrs & WIDE_CONT != 0 {
            self.grid[first] = self.erased_cell();
            self.link_grid[first] = 0;
        }
        self.wrap_pending = false;
    }

    fn delete_chars(&mut self, n: usize) {
        let row = self.cursor_row;
        let col = self.cursor_col;
        let n = n.min(self.cols - col);
        if n == 0 {
            return;
        }
        self.break_wide_at(row, col);
        for c in col..self.cols - n {
            let dst = row * self.cols + c;
            let src = dst + n;
            self.grid[dst] = self.grid[src];
            self.link_grid[dst] = self.link_grid[src];
        }
        for c in self.cols - n..self.cols {
            let idx = row * self.cols + c;
            self.grid[idx] = self.erased_cell();
            self.link_grid[idx] = 0;
        }
        self.wrap_pending = false;
    }

    fn insert_lines(&mut self, n: usize) {
        let row = self.cursor_row;
        if row < self.scroll_top || row > self.scroll_bottom {
            return;
        }
        let n = n.min(self.scroll_bottom - row + 1);
        if n == 0 {
            return;
        }
        for r in (row + n..=self.scroll_bottom).rev() {
            let src = (r - n) * self.cols;
            let dst = r * self.cols;
            for c in 0..self.cols {
                self.grid[dst + c] = self.grid[src + c];
                self.link_grid[dst + c] = self.link_grid[src + c];
            }
            self.line_cont[r] = self.line_cont[r - n];
        }
        for r in row..row + n {
            for c in 0..self.cols {
                let idx = r * self.cols + c;
                self.grid[idx] = self.erased_cell();
                self.link_grid[idx] = 0;
            }
            self.line_cont[r] = false;
        }
        // The first shifted line now sits below blank inserted lines, so any
        // soft-wrap continuation into it is broken.
        if row + n <= self.scroll_bottom {
            self.line_cont[row + n] = false;
        }
        self.cursor_col = 0;
        self.wrap_pending = false;
    }

    fn delete_lines(&mut self, n: usize) {
        let row = self.cursor_row;
        if row < self.scroll_top || row > self.scroll_bottom {
            return;
        }
        let n = n.min(self.scroll_bottom - row + 1);
        if n == 0 {
            return;
        }
        let blank_from = self.scroll_bottom + 1 - n;
        if row + n <= self.scroll_bottom {
            for r in row..=self.scroll_bottom - n {
                let src = (r + n) * self.cols;
                let dst = r * self.cols;
                for c in 0..self.cols {
                    self.grid[dst + c] = self.grid[src + c];
                    self.link_grid[dst + c] = self.link_grid[src + c];
                }
                self.line_cont[r] = self.line_cont[r + n];
            }
            // The deleted block took the predecessor of the first shifted line.
            self.line_cont[row] = false;
        }
        for r in blank_from..=self.scroll_bottom {
            for c in 0..self.cols {
                let idx = r * self.cols + c;
                self.grid[idx] = self.erased_cell();
                self.link_grid[idx] = 0;
            }
            self.line_cont[r] = false;
        }
        self.cursor_col = 0;
        self.wrap_pending = false;
    }

    // ---------------------------------------------------------------------
    // SGR
    // ---------------------------------------------------------------------

    fn apply_sgr(&mut self, groups: &[Vec<u32>]) {
        if groups.is_empty() {
            self.pen_reset();
            return;
        }
        let mut i = 0;
        while i < groups.len() {
            let g = &groups[i];
            let code = g.first().copied().unwrap_or(0);
            let mut next = i + 1;
            match code {
                0 => self.pen_reset(),
                1 => self.pen_attrs |= BOLD,
                2 => self.pen_attrs |= DIM,
                3 => self.pen_attrs |= ITALIC,
                4 => {
                    if g.len() >= 2 {
                        let sub = g[1];
                        if sub == 0 {
                            self.pen_attrs &= !UNDERLINE;
                            self.pen_attrs = with_underline_style(self.pen_attrs, 0);
                        } else if sub <= 5 {
                            // SGR 4:x — 1 single, 2 double, 3 curly, 4 dotted, 5 dashed;
                            // internal style codes are 0-based (0=single .. 4=dashed).
                            self.pen_attrs |= UNDERLINE;
                            self.pen_attrs =
                                with_underline_style(self.pen_attrs, (sub - 1) as u8);
                        }
                    } else {
                        self.pen_attrs |= UNDERLINE;
                        self.pen_attrs = with_underline_style(self.pen_attrs, 0);
                    }
                }
                5 => self.pen_attrs |= BLINK,
                7 => self.pen_attrs |= REVERSE,
                8 => self.pen_attrs |= HIDDEN,
                9 => self.pen_attrs |= STRIKETHROUGH,
                21 => {
                    // xterm: SGR 21 = doubly underlined.
                    self.pen_attrs |= UNDERLINE;
                    self.pen_attrs = with_underline_style(self.pen_attrs, 1);
                }
                22 => self.pen_attrs &= !(BOLD | DIM),
                23 => self.pen_attrs &= !ITALIC,
                24 => {
                    self.pen_attrs &= !UNDERLINE;
                    self.pen_attrs = with_underline_style(self.pen_attrs, 0);
                }
                25 => self.pen_attrs &= !BLINK,
                27 => self.pen_attrs &= !REVERSE,
                28 => self.pen_attrs &= !HIDDEN,
                29 => self.pen_attrs &= !STRIKETHROUGH,
                30..=37 => self.pen_fg = Color::Indexed((code - 30) as u8),
                38 => {
                    let (color, adv) = parse_extended_color(groups, i);
                    if let Some(c) = color {
                        self.pen_fg = c;
                    }
                    next = adv;
                }
                39 => self.pen_fg = Color::Default,
                40..=47 => self.pen_bg = Color::Indexed((code - 40) as u8),
                48 => {
                    let (color, adv) = parse_extended_color(groups, i);
                    if let Some(c) = color {
                        self.pen_bg = c;
                    }
                    next = adv;
                }
                49 => self.pen_bg = Color::Default,
                90..=97 => self.pen_fg = Color::Indexed((code - 90 + 8) as u8),
                100..=107 => self.pen_bg = Color::Indexed((code - 100 + 8) as u8),
                _ => {}
            }
            i = if next <= i { i + 1 } else { next };
        }
    }

    // ---------------------------------------------------------------------
    // Resize / public accessors
    // ---------------------------------------------------------------------

    /// Resize the screen. On the main screen content is reflowed: soft-wrapped
    /// lines are joined back into logical lines and re-wrapped at the new width
    /// (wide characters are never split; cells keep their attributes/colors and
    /// OSC 8 links). Lines pushed off the top go to the scrollback with their
    /// continuation flags. The cursor follows the same logical position.
    /// The alternate screen keeps the xterm-like clip/pad behaviour (no reflow)
    /// and is reset on resize, as before.
    pub fn resize(&mut self, cols: usize, rows: usize) {
        let cols = cols.max(1);
        let rows = rows.max(1);
        if cols == self.cols && rows == self.rows {
            return;
        }
        if self.alt {
            let mut new_grid = vec![Cell::blank(); cols * rows];
            let mut new_links = vec![0u32; cols * rows];
            let copy_rows = rows.min(self.rows);
            let copy_cols = cols.min(self.cols);
            for r in 0..copy_rows {
                for c in 0..copy_cols {
                    new_grid[r * cols + c] = self.grid[r * self.cols + c];
                    new_links[r * cols + c] = self.link_grid[r * self.cols + c];
                }
            }
            self.grid = new_grid;
            self.link_grid = new_links;
            self.cols = cols;
            self.rows = rows;
            self.tab_stops = default_tabs(cols);
            // Old scrollback lines are clipped to the new width (no reflow on
            // the alt-screen path), keeping their flag vector in sync.
            for line in self.scrollback.iter_mut() {
                if line.len() > cols {
                    line.truncate(cols);
                }
            }
            self.cursor_row = self.cursor_row.min(rows - 1);
            self.cursor_col = self.cursor_col.min(cols - 1);
            self.scroll_top = 0;
            self.scroll_bottom = rows - 1;
            self.wrap_pending = false;
            self.line_cont = vec![false; rows];
            self.alt = false;
            self.main_saved = None;
            return;
        }
        self.reflow_resize(cols, rows);
    }

    /// Per-row soft-wrap continuation flag for the visible screen.
    pub fn line_continuation(&self) -> &[bool] {
        &self.line_cont
    }

    /// Per-line soft-wrap continuation flag parallel to `scrollback()`.
    pub fn scrollback_continuation(&self) -> &[bool] {
        &self.scrollback_cont
    }

    fn set_line_cont(&mut self, row: usize, v: bool) {
        if !self.alt && row < self.line_cont.len() {
            self.line_cont[row] = v;
        }
    }

    /// Main-screen reflow used by [`Screen::resize`].
    fn reflow_resize(&mut self, cols: usize, rows: usize) {
        let old_cols = self.cols;
        let old_rows = self.rows;

        // Input rows: scrollback (oldest first) followed by the visible screen.
        struct InRow {
            cells: Vec<Cell>,
            links: Vec<u32>,
            cont: bool,
        }
        let mut input: Vec<InRow> = Vec::with_capacity(self.scrollback.len() + old_rows);
        for (i, line) in self.scrollback.iter().enumerate() {
            let mut cells = line.clone();
            cells.resize(old_cols, Cell::blank());
            let cont = self.scrollback_cont.get(i).copied().unwrap_or(false);
            input.push(InRow { cells, links: vec![0; old_cols], cont });
        }
        // Trailing blank rows below the cursor are empty screen space, not
        // logical lines: drop them so they don't inflate the reflowed height.
        let mut keep_rows = old_rows;
        while keep_rows > self.cursor_row + 1 {
            let r = keep_rows - 1;
            let cont = self.line_cont.get(r).copied().unwrap_or(false);
            let mut blank = !cont;
            if blank {
                for c in 0..old_cols {
                    let cell = self.grid[r * old_cols + c];
                    let link = self.link_grid[r * old_cols + c];
                    if !(cell.ch == ' ' && cell.attrs & WIDE_CONT == 0 && link == 0) {
                        blank = false;
                        break;
                    }
                }
            }
            if blank {
                keep_rows -= 1;
            } else {
                break;
            }
        }
        for r in 0..keep_rows {
            let cells = self.grid[r * old_cols..(r + 1) * old_cols].to_vec();
            let links = self.link_grid[r * old_cols..(r + 1) * old_cols].to_vec();
            let cont = self.line_cont.get(r).copied().unwrap_or(false);
            input.push(InRow { cells, links, cont });
        }

        // Join rows into logical lines: a row with `cont` continues the
        // previous row; explicit lines stay separate.
        let mut group_of: Vec<usize> = Vec::with_capacity(input.len());
        let mut base_of: Vec<usize> = Vec::with_capacity(input.len());
        let mut groups: Vec<Vec<(Cell, u32)>> = Vec::new();
        for row in &input {
            let continues = row.cont && !groups.is_empty();
            if continues {
                let g = groups.len() - 1;
                group_of.push(g);
                // A wide char that did not fit at the end of the previous row
                // leaves a padding blank there; drop it when the next row
                // starts with that wide char so it is not glued as a space.
                if row.cells.first().map(|c| c.attrs & WIDE != 0).unwrap_or(false) {
                    while let Some(&(c, _)) = groups[g].last() {
                        if c.ch == ' ' && c.attrs & WIDE_CONT == 0 {
                            groups[g].pop();
                        } else {
                            break;
                        }
                    }
                }
                base_of.push(groups[g].len());
                for c in 0..old_cols {
                    groups[g].push((row.cells[c], row.links[c]));
                }
            } else {
                let g = groups.len();
                groups.push(Vec::with_capacity(old_cols));
                group_of.push(g);
                base_of.push(0);
                for c in 0..old_cols {
                    groups[g].push((row.cells[c], row.links[c]));
                }
            }
        }

        // Logical cursor position (combined row index + offset in its group).
        let cur_in = self.scrollback.len() + self.cursor_row.min(old_rows - 1);
        let cur_group = group_of.get(cur_in).copied().unwrap_or(group_of.len().saturating_sub(1));
        let mut cur_offset = base_of.get(cur_in).copied().unwrap_or(0)
            + self.cursor_col.min(old_cols.saturating_sub(1))
            + if self.wrap_pending { 1 } else { 0 };

        struct OutRow {
            cells: Vec<Cell>,
            links: Vec<u32>,
            cont: bool,
        }
        let mut out: Vec<OutRow> = Vec::with_capacity(groups.len() + 4);
        let mut cur_new_row = 0usize;
        let mut cur_new_col = 0usize;
        let mut cur_new_wrap = false;

        for (gi, gcells) in groups.iter().enumerate() {
            // Trim trailing blanks of the logical line.
            let mut len = gcells.len();
            while len > 0 {
                let c = gcells[len - 1].0;
                if c.ch == ' ' && c.attrs & WIDE_CONT == 0 {
                    len -= 1;
                } else {
                    break;
                }
            }
            let total_cells = len;
            let is_cursor_group = gi == cur_group;
            let out_start = out.len();

            let mut row_cells: Vec<Cell> = Vec::with_capacity(cols);
            let mut row_links: Vec<u32> = Vec::with_capacity(cols);
            let mut first_row = true;
            // logical cell index -> (output row index, column, cell width)
            let mut placed: Vec<(usize, usize, usize)> = if is_cursor_group {
                Vec::with_capacity(total_cells)
            } else {
                Vec::new()
            };

            let finish_row = |out: &mut Vec<OutRow>,
                              row_cells: &mut Vec<Cell>,
                              row_links: &mut Vec<u32>,
                              cont: bool| {
                while row_cells.len() < cols {
                    row_cells.push(Cell::blank());
                    row_links.push(0);
                }
                out.push(OutRow {
                    cells: std::mem::take(row_cells),
                    links: std::mem::take(row_links),
                    cont,
                });
            };

            let mut j = 0usize;
            while j < total_cells {
                let (cell, link) = gcells[j];
                let mut width = 1usize;
                let pair = cell.attrs & WIDE != 0
                    && j + 1 < total_cells
                    && gcells[j + 1].0.attrs & WIDE_CONT != 0
                    && cols >= 2;
                if pair {
                    width = 2;
                }
                if row_cells.len() + width > cols {
                    finish_row(&mut out, &mut row_cells, &mut row_links, !first_row);
                    first_row = false;
                }
                let col = row_cells.len();
                if pair {
                    let (c0, l0) = gcells[j];
                    let (c1, l1) = gcells[j + 1];
                    row_cells.push(c0);
                    row_links.push(l0);
                    row_cells.push(c1);
                    row_links.push(l1);
                    if is_cursor_group {
                        placed.push((out.len(), col, 2));
                        placed.push((out.len(), col, 2));
                    }
                    j += 2;
                } else {
                    let mut c0 = cell;
                    if c0.attrs & WIDE != 0 {
                        // Wide char on a 1-column screen (or unpaired): demote.
                        c0.attrs &= !WIDE;
                    } else if c0.attrs & WIDE_CONT != 0 {
                        c0.attrs &= !WIDE_CONT;
                    }
                    row_cells.push(c0);
                    row_links.push(link);
                    if is_cursor_group {
                        placed.push((out.len(), col, 1));
                    }
                    j += 1;
                }
            }
            if !row_cells.is_empty() || out.len() == out_start {
                finish_row(&mut out, &mut row_cells, &mut row_links, !first_row);
            }

            if is_cursor_group {
                if cur_offset > total_cells {
                    cur_offset = total_cells;
                }
                if total_cells == 0 {
                    cur_new_row = out_start;
                    cur_new_col = 0;
                    cur_new_wrap = false;
                } else if cur_offset < total_cells {
                    let (orow, ocol, _) = placed[cur_offset];
                    cur_new_row = orow;
                    cur_new_col = ocol;
                    cur_new_wrap = false;
                } else {
                    let (orow, ocol, w) = placed[total_cells - 1];
                    let c = ocol + w;
                    if c >= cols {
                        cur_new_row = orow;
                        cur_new_col = cols - 1;
                        cur_new_wrap = true;
                    } else {
                        cur_new_row = orow;
                        cur_new_col = c;
                        cur_new_wrap = false;
                    }
                }
            }
        }

        let total = out.len();
        let cur_out = cur_new_row.min(total.saturating_sub(1));
        // Choose the visible window: bottom-anchored when the cursor is inside
        // it, cursor aligned to the top if the cursor is too low, otherwise keep
        // the top rows and drop the tail (old clipping behaviour).
        let start = if total <= rows {
            0
        } else {
            let bottom_start = total - rows;
            if cur_out >= bottom_start {
                bottom_start
            } else if cur_out >= rows {
                cur_out
            } else {
                0
            }
        };

        let mut new_grid = vec![Cell::blank(); cols * rows];
        let mut new_links = vec![0u32; cols * rows];
        let mut new_cont = vec![false; rows];
        for r in 0..rows {
            let oi = start + r;
            if oi >= total {
                break;
            }
            let orow = &out[oi];
            for c in 0..cols {
                let cell = orow.cells.get(c).copied().unwrap_or_else(Cell::blank);
                let link = orow.links.get(c).copied().unwrap_or(0);
                new_grid[r * cols + c] = cell;
                new_links[r * cols + c] = link;
            }
            new_cont[r] = orow.cont;
        }

        let keep_from = start.saturating_sub(self.scrollback_cap);
        let new_sb: Vec<Vec<Cell>> = out[keep_from..start]
            .iter()
            .map(|r| r.cells.clone())
            .collect();
        let new_sb_cont: Vec<bool> = out[keep_from..start].iter().map(|r| r.cont).collect();

        self.grid = new_grid;
        self.link_grid = new_links;
        self.line_cont = new_cont;
        self.cols = cols;
        self.rows = rows;
        self.scrollback = new_sb;
        self.scrollback_cont = new_sb_cont;
        self.tab_stops = default_tabs(cols);
        self.scroll_top = 0;
        self.scroll_bottom = rows - 1;
        let screen_row = cur_out.saturating_sub(start).min(rows - 1);
        self.cursor_row = screen_row;
        self.cursor_col = cur_new_col.min(cols - 1);
        self.wrap_pending = cur_new_wrap && cur_out >= start && cur_out - start < rows;
    }

    pub fn cols(&self) -> usize {
        self.cols
    }
    pub fn rows(&self) -> usize {
        self.rows
    }
    /// Current screen cells, row-major, `cols() * rows()` entries.
    pub fn cells(&self) -> &[Cell] {
        &self.grid
    }
    /// Cell at `(row, col)`; out-of-range coordinates return a blank cell.
    pub fn cell_at(&self, row: usize, col: usize) -> Cell {
        if row >= self.rows || col >= self.cols {
            return Cell::blank();
        }
        self.grid[row * self.cols + col]
    }
    pub fn alt_screen(&self) -> bool {
        self.alt
    }
    pub fn cursor(&self) -> (usize, usize) {
        (self.cursor_row.min(self.rows - 1), self.cursor_col.min(self.cols - 1))
    }
    pub fn cursor_visible(&self) -> bool {
        self.cursor_visible
    }
    pub fn title(&self) -> &str {
        &self.title
    }
    pub fn app_cursor_keys(&self) -> bool {
        self.app_cursor_keys
    }
    pub fn bracketed_paste(&self) -> bool {
        self.bracketed_paste
    }
    pub fn mouse_mode(&self) -> u16 {
        self.mouse_mode
    }
    /// Current working directory reported by OSC 7 (path part for `file://` URIs).
    pub fn cwd(&self) -> Option<&str> {
        self.cwd.as_deref()
    }
    /// Payload of the last OSC 133 shell-integration marker.
    pub fn last_osc133(&self) -> Option<&str> {
        self.last_osc133.as_deref()
    }
    /// Drain the OSC 133 markers seen since the last call (in arrival order).
    /// `last_osc133()` still holds the latest raw payload.
    pub fn take_osc133(&mut self) -> Vec<Osc133> {
        std::mem::take(&mut self.osc133_events)
    }
    /// OSC 1 icon title (window title is `title()`).
    pub fn icon_title(&self) -> &str {
        &self.icon_title
    }

    /// DECSCUSR cursor shape (0 block, 1 block, 2 steady block, 3 underline, 4 steady underline, 5 bar, 6 steady bar).
    pub fn cursor_shape(&self) -> u8 {
        self.cursor_shape
    }

    /// Kitty keyboard protocol flags (last CSI > flags u / CSI = flags ; mode u).
    pub fn kitty_flags(&self) -> u16 {
        self.kitty_flags
    }

    /// DECSET 2026 (synchronized output) state.
    pub fn synchronized_output(&self) -> bool {
        self.sync_output
    }

    /// Last accepted OSC 52 clipboard set (`None` until one arrives or after RIS).
    pub fn osc52(&self) -> Option<&Osc52Clip> {
        self.osc52.as_ref()
    }

    /// Number of accepted OSC 52 sets since creation (reset to 0 by RIS).
    pub fn osc52_seq(&self) -> u64 {
        self.osc52_seq
    }
    /// Pending reply bytes to write back to the PTY (DA, DSR, …).
    pub fn take_responses(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.responses)
    }
    /// True once if BEL was received since the last call.
    pub fn take_bell(&mut self) -> bool {
        std::mem::replace(&mut self.bell, false)
    }
    /// Lines scrolled off the top of the main screen, oldest first.
    pub fn scrollback(&self) -> &Vec<Vec<Cell>> {
        &self.scrollback
    }
    pub fn scrollback_len(&self) -> usize {
        self.scrollback.len()
    }
    /// Screen text: rows joined with '\n', trailing blanks trimmed per line.
    pub fn text(&self) -> String {
        let mut out = String::new();
        for r in 0..self.rows {
            if r > 0 {
                out.push('\n');
            }
            out.push_str(&self.row_text(r));
        }
        out
    }
    /// Cells of one row (current screen) as text, trailing blanks trimmed.
    pub fn row_text(&self, r: usize) -> String {
        if r >= self.rows {
            return String::new();
        }
        let mut s = String::new();
        for c in 0..self.cols {
            let cell = &self.grid[r * self.cols + c];
            if cell.attrs & WIDE_CONT != 0 {
                continue;
            }
            s.push(cell.ch);
        }
        let trimmed = s.trim_end().len();
        s.truncate(trimmed);
        s
    }
    /// Full text including scrollback (oldest scrolled-off lines first).
    pub fn text_with_scrollback(&self) -> String {
        let mut lines: Vec<String> = Vec::with_capacity(self.scrollback.len() + self.rows);
        for line in &self.scrollback {
            let mut s = String::new();
            for cell in line {
                if cell.attrs & WIDE_CONT != 0 {
                    continue;
                }
                s.push(cell.ch);
            }
            let trimmed = s.trim_end().len();
            s.truncate(trimmed);
            lines.push(s);
        }
        for r in 0..self.rows {
            lines.push(self.row_text(r));
        }
        lines.join("\n")
    }
    /// Hard reset (RIS): blanks, default pen, main screen, cursor home,
    /// modes default, alternate screen dropped, scrollback cleared, parser
    /// state reset, and metadata cleared (title, icon title, OSC 7 cwd).
    pub fn reset(&mut self) {
        self.title.clear();
        self.icon_title.clear();
        self.cwd = None;
        self.grid = vec![Cell::blank(); self.cols * self.rows];
        self.link_grid = vec![0; self.cols * self.rows];
        self.line_cont = vec![false; self.rows];
        self.link_uris.clear();
        self.cur_link = 0;
        self.kitty_stack.clear();
        self.kitty_flags = 0;
        self.cursor_shape = 0;
        self.osc52 = None;
        self.osc52_seq = 0;
        self.cursor_row = 0;
        self.cursor_col = 0;
        self.cursor_visible = true;
        self.alt = false;
        self.main_saved = None;
        self.saved_cursor = None;
        self.scroll_top = 0;
        self.scroll_bottom = self.rows - 1;
        self.pen_fg = Color::Default;
        self.pen_bg = Color::Default;
        self.pen_attrs = 0;
        self.wrap_pending = false;
        self.autowrap = true;
        self.insert_mode = false;
        self.app_cursor_keys = false;
        self.bracketed_paste = false;
        self.mouse_mode = 0;
        self.sync_output = false;
        self.origin_mode = false;
        self.tab_stops = default_tabs(self.cols);
        self.scrollback.clear();
        self.scrollback_cont.clear();
        self.utf8_pending.clear();
        self.last_printed = None;
        self.state = State::Ground;
        self.esc_inter.clear();
        self.osc_buf.clear();
        self.csi_clear();
    }
}

fn default_tabs(cols: usize) -> Vec<bool> {
    (0..cols).map(|c| c > 0 && c % 8 == 0).collect()
}

fn set_bit(mask: &mut u16, bit: u16, on: bool) {
    if on {
        *mask |= bit;
    } else {
        *mask &= !bit;
    }
}

/// True when `s` is syntactically valid base64 (empty allowed: it means clear).
/// Padding is optional only for the empty string; an unpadded non-empty
/// payload is rejected as malformed.
fn is_base64_payload(s: &str) -> bool {
    if s.is_empty() {
        return true;
    }
    if s.len() % 4 != 0 {
        return false;
    }
    let eq = s.find('=').unwrap_or(s.len());
    if s.len() - eq > 2 {
        return false;
    }
    let body = &s.as_bytes()[..eq];
    if !body
        .iter()
        .all(|&b| b.is_ascii_alphanumeric() || b == b'+' || b == b'/')
    {
        return false;
    }
    s.as_bytes()[eq..].iter().all(|&b| b == b'=')
}

fn parse_osc7(rest: &str) -> String {
    if let Some(after) = rest.strip_prefix("file://") {
        if let Some(idx) = after.find('/') {
            return after[idx..].to_string();
        }
        return "/".to_string();
    }
    rest.to_string()
}

/// Parse `38`/`48` extended color starting at group `i`.
/// Supports `;5;n`, `;2;r;g;b`, `:5:n`, `:2:r:g:b` and `:2:colorspace:r:g:b`.
/// Values above 255 are clamped to 255; a non-color introducer (e.g. `38;9`)
/// is ignored without consuming the next SGR parameter.
/// Returns `(color, next_group_index)`.
fn parse_extended_color(groups: &[Vec<u32>], i: usize) -> (Option<Color>, usize) {
    let clamp = |v: u32| v.min(255) as u8;
    let g = &groups[i];
    if g.len() >= 3 {
        let mode = g[1];
        if mode == 5 {
            return (Some(Color::Indexed(clamp(g[2]))), i + 1);
        }
        if mode == 2 {
            if g.len() >= 6 {
                return (
                    Some(Color::Rgb(clamp(g[3]), clamp(g[4]), clamp(g[5]))),
                    i + 1,
                );
            }
            if g.len() >= 5 {
                return (
                    Some(Color::Rgb(clamp(g[2]), clamp(g[3]), clamp(g[4]))),
                    i + 1,
                );
            }
        }
        return (None, i + 1);
    }
    let mode = groups
        .get(i + 1)
        .and_then(|x| x.first())
        .copied()
        .unwrap_or(0);
    if mode == 5 {
        let val = groups
            .get(i + 2)
            .and_then(|x| x.first())
            .copied()
            .unwrap_or(0);
        let next = (i + 3).min(groups.len());
        return (Some(Color::Indexed(clamp(val))), next);
    }
    if mode == 2 {
        if i + 4 < groups.len() {
            let r = groups[i + 2].first().copied().unwrap_or(0);
            let gg = groups[i + 3].first().copied().unwrap_or(0);
            let b = groups[i + 4].first().copied().unwrap_or(0);
            return (
                Some(Color::Rgb(clamp(r), clamp(gg), clamp(b))),
                (i + 5).min(groups.len()),
            );
        }
        return (None, groups.len());
    }
    (None, i + 1)
}

// ---------------------------------------------------------------- cold restore

impl Screen {
    /// Cold restore (S2): replace screen + scrollback content with plain-text
    /// lines. `lines` = scrollback lines followed by up to `rows()` screen
    /// lines; `scrollback_lines` says how many leading lines belong to the
    /// scrollback. Attributes are reset to defaults; no escape sequences are
    /// parsed. The cursor is placed at the end of the last non-empty screen
    /// line so a freshly spawned shell prompt appends after the restored text.
    pub fn restore_lines(&mut self, lines: &[String], scrollback_lines: usize) {
        self.reset();
        self.scrollback.clear();
        self.scrollback_cont.clear();
        let sb = scrollback_lines.min(lines.len()).min(self.scrollback_cap);
        for line in &lines[..sb] {
            let cells = self.text_line_to_cells(line);
            self.scrollback.push(cells);
            // Restored text is plain lines: never soft-wrapped continuations.
            self.scrollback_cont.push(false);
        }
        self.grid = vec![Cell::blank(); self.cols * self.rows];
        let screen_lines = &lines[sb..];
        for (r, line) in screen_lines.iter().take(self.rows).enumerate() {
            let cells = self.text_line_to_cells(line);
            for c in 0..self.cols.min(cells.len()) {
                self.grid[r * self.cols + c] = cells[c];
            }
        }
        let mut last_row = 0usize;
        let mut last_len = 0usize;
        for r in 0..self.rows {
            let mut len = 0usize;
            for c in 0..self.cols {
                let cell = &self.grid[r * self.cols + c];
                if cell.ch != ' ' && cell.attrs & WIDE_CONT == 0 {
                    len = c + 1;
                }
            }
            if len > 0 {
                last_row = r;
                last_len = len;
            }
        }
        self.cursor_row = last_row;
        self.cursor_col = last_len.min(self.cols.saturating_sub(1));
        self.wrap_pending = false;
        self.utf8_pending.clear();
    }

    /// One text line -> cells (handles double-width chars; truncates to cols).
    fn text_line_to_cells(&self, line: &str) -> Vec<Cell> {
        let mut cells: Vec<Cell> = Vec::with_capacity(self.cols);
        let mut col = 0usize;
        for ch in line.chars() {
            let w = unicode_width::UnicodeWidthChar::width(ch).unwrap_or(1).max(1);
            if col + w > self.cols {
                break;
            }
            if w == 2 {
                let mut c = Cell::blank();
                c.ch = ch;
                c.attrs |= WIDE;
                cells.push(c);
                let mut cont = Cell::blank();
                cont.attrs |= WIDE_CONT;
                cells.push(cont);
            } else {
                let mut c = Cell::blank();
                c.ch = ch;
                cells.push(c);
            }
            col += w;
        }
        cells
    }
}

#[cfg(test)]
mod restore_tests {
    use super::*;

    #[test]
    fn restore_lines_seeds_scrollback_and_screen() {
        let mut s = Screen::new(20, 3);
        let lines: Vec<String> = vec![
            "old-1".into(),
            "old-2".into(),
            "line-A".into(),
            "line-B".into(),
            "last".into(),
        ];
        s.restore_lines(&lines, 2);
        assert_eq!(s.scrollback_len(), 2);
        assert_eq!(s.text(), "line-A\nline-B\nlast");
        assert_eq!(s.cursor(), (2, 4));
        assert_eq!(s.text_with_scrollback(), "old-1\nold-2\nline-A\nline-B\nlast");
    }

    #[test]
    fn restore_lines_truncates_wide_and_long() {
        let mut s = Screen::new(5, 2);
        s.restore_lines(&["abcdefg".into(), "中文字".into()], 0);
        assert_eq!(s.row_text(0), "abcde");
        // 中 (2 cols) 文 (2 cols) 字 (2 cols, truncated: only 中 文 fit in 5 cols)
        assert_eq!(s.row_text(1), "中文");
        // last non-empty screen row is 1; last changed cell is '文' at col 2 -> cursor col 3
        assert_eq!(s.cursor(), (1, 3));
    }
}

#[cfg(test)]
mod osc133_tests {
    use super::*;

    fn feed(s: &mut Screen, seq: &[u8]) {
        s.feed(seq);
    }

    #[test]
    fn osc133_abc_events_are_collected() {
        let mut s = Screen::new(20, 3);
        feed(&mut s, b"\x1b]133;A\x07");
        feed(&mut s, b"\x1b]133;B\x07");
        feed(&mut s, b"\x1b]133;C\x1b\\");
        let evs = s.take_osc133();
        let kinds: Vec<char> = evs.iter().map(|e| e.kind).collect();
        assert_eq!(kinds, vec!['A', 'B', 'C']);
        assert!(evs.iter().all(|e| e.payload.is_empty()));
        assert_eq!(s.last_osc133(), Some("C"));
        assert!(s.take_osc133().is_empty(), "take drains the accumulator");
        assert_eq!(s.row_text(0), "", "markers never touch the screen");
        assert_eq!(s.cursor(), (0, 0));
    }

    #[test]
    fn osc133_d_exit_codes() {
        let mut s = Screen::new(20, 3);
        feed(&mut s, b"\x1b]133;D;0\x07");
        feed(&mut s, b"\x1b]133;D;7\x1b\\");
        let evs = s.take_osc133();
        assert_eq!(evs.len(), 2);
        assert_eq!(evs[0], Osc133 { kind: 'D', payload: "0".into() });
        assert_eq!(evs[1], Osc133 { kind: 'D', payload: "7".into() });
        assert_eq!(s.last_osc133(), Some("D;7"));
    }

    #[test]
    fn osc133_payloads_with_semicolons_and_cmd() {
        let mut s = Screen::new(20, 3);
        feed(&mut s, b"\x1b]133;B;cmd=ls -la\x07");
        feed(&mut s, b"\x1b]133;D;1;aid=123;foo=a;b\x1b\\");
        feed(&mut s, b"\x1b]133;P;k=v;x=y\x07");
        let evs = s.take_osc133();
        assert_eq!(
            evs,
            vec![
                Osc133 { kind: 'B', payload: "cmd=ls -la".into() },
                Osc133 { kind: 'D', payload: "1;aid=123;foo=a;b".into() },
                Osc133 { kind: 'P', payload: "k=v;x=y".into() },
            ]
        );
    }

    #[test]
    fn osc133_unknown_kind_and_garbage_do_not_break_screen() {
        let mut s = Screen::new(10, 2);
        feed(&mut s, b"hi\x1b]133;Z;whatever\x07");
        feed(&mut s, b"\x1b]133;\x07"); // no kind char
        feed(&mut s, b"\x1b]133;Q\x1b\\");
        feed(&mut s, b"\x1b]999;junk\x07");
        let evs = s.take_osc133();
        assert!(evs.is_empty(), "unknown kinds are ignored: {evs:?}");
        assert_eq!(s.row_text(0), "hi");
        feed(&mut s, b"!\x1b]133;D;0\x07");
        assert_eq!(s.row_text(0), "hi!");
        let evs = s.take_osc133();
        assert_eq!(evs.len(), 1);
        assert_eq!(evs[0].kind, 'D');
    }

    #[test]
    fn osc133_split_across_feeds() {
        let mut s = Screen::new(20, 3);
        feed(&mut s, b"\x1b]133;D;");
        feed(&mut s, b"42\x1b");
        assert!(s.take_osc133().is_empty());
        feed(&mut s, b"\\");
        let evs = s.take_osc133();
        assert_eq!(evs, vec![Osc133 { kind: 'D', payload: "42".into() }]);
    }
}

#[cfg(test)]
mod osc52_tests {
    use super::*;

    #[test]
    fn osc52_valid_clipboard_set() {
        let mut s = Screen::new(20, 3);
        assert!(s.osc52().is_none());
        assert_eq!(s.osc52_seq(), 0);
        s.feed(b"\x1b]52;c;SGVsbG8=\x07");
        assert_eq!(
            s.osc52(),
            Some(&Osc52Clip { target: "c".into(), data: "SGVsbG8=".into() })
        );
        assert_eq!(s.osc52_seq(), 1);
        assert!(s.take_responses().is_empty(), "set produces no reply");
    }

    #[test]
    fn osc52_primary_target_is_accepted() {
        let mut s = Screen::new(20, 3);
        s.feed(b"\x1b]52;p;T1NDNTI=\x1b\\");
        assert_eq!(
            s.osc52(),
            Some(&Osc52Clip { target: "p".into(), data: "T1NDNTI=".into() })
        );
        assert_eq!(s.osc52_seq(), 1);
    }

    #[test]
    fn osc52_empty_data_is_clear_and_bumps_seq() {
        let mut s = Screen::new(20, 3);
        s.feed(b"\x1b]52;c;SGVsbG8=\x07");
        s.feed(b"\x1b]52;c;\x07");
        assert_eq!(s.osc52(), Some(&Osc52Clip { target: "c".into(), data: String::new() }));
        assert_eq!(s.osc52_seq(), 2);
    }

    #[test]
    fn osc52_query_is_ignored_without_reply() {
        let mut s = Screen::new(20, 3);
        s.feed(b"\x1b]52;c;?\x07");
        assert!(s.osc52().is_none());
        assert_eq!(s.osc52_seq(), 0);
        assert!(s.take_responses().is_empty(), "query must not reply");
        s.feed(b"\x1b]52;c;SGVsbG8=\x07");
        s.feed(b"\x1b]52;c;?\x07");
        assert_eq!(
            s.osc52(),
            Some(&Osc52Clip { target: "c".into(), data: "SGVsbG8=".into() })
        );
        assert_eq!(s.osc52_seq(), 1, "query does not bump seq");
        assert!(s.take_responses().is_empty());
    }

    #[test]
    fn osc52_garbage_does_not_replace_previous() {
        let mut s = Screen::new(20, 3);
        s.feed(b"\x1b]52;c;SGVsbG8=\x07");
        let before = s.osc52().cloned();
        assert_eq!(s.osc52_seq(), 1);
        // Not base64 / malformed / unsupported target / no separator.
        s.feed(b"\x1b]52;c;!!!not base64\x07");
        s.feed(b"\x1b]52;c;abc\x07");
        s.feed(b"\x1b]52;x;SGVsbG8=\x07");
        s.feed(b"\x1b]52;c\x07");
        s.feed(b"\x1b]52;c;AAAA====\x07");
        assert_eq!(s.osc52(), before.as_ref(), "previous OSC 52 survives garbage");
        assert_eq!(s.osc52_seq(), 1, "garbage does not bump seq");
        s.feed(b"ok");
        assert_eq!(s.row_text(0), "ok", "screen keeps working after garbage");
    }

    #[test]
    fn osc52_seq_increments_per_set() {
        let mut s = Screen::new(20, 3);
        s.feed(b"\x1b]52;c;SGVsbG8=\x07");
        s.feed(b"\x1b]52;c;V29ybGQ=\x07");
        assert_eq!(s.osc52_seq(), 2);
        assert_eq!(
            s.osc52(),
            Some(&Osc52Clip { target: "c".into(), data: "V29ybGQ=".into() })
        );
    }

    #[test]
    fn osc52_reset_by_ris() {
        let mut s = Screen::new(20, 3);
        s.feed(b"\x1b]52;c;SGVsbG8=\x07");
        assert_eq!(s.osc52_seq(), 1);
        s.feed(b"\x1bc");
        assert!(s.osc52().is_none(), "RIS clears osc52");
        assert_eq!(s.osc52_seq(), 0, "RIS resets osc52_seq");
        s.feed(b"\x1b]52;c;T1NDNTI=\x07");
        assert_eq!(s.osc52_seq(), 1, "seq restarts after RIS");
    }

    #[test]
    fn osc52_split_across_feeds_and_st_terminator() {
        let mut s = Screen::new(20, 3);
        s.feed(b"\x1b]52;c;SGVs");
        assert!(s.osc52().is_none());
        s.feed(b"bG8=\x1b");
        assert!(s.osc52().is_none());
        s.feed(b"\\");
        assert_eq!(
            s.osc52(),
            Some(&Osc52Clip { target: "c".into(), data: "SGVsbG8=".into() })
        );
        assert_eq!(s.osc52_seq(), 1);
    }
}
