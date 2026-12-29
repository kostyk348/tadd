//! Pure S2 interaction state (no winit / no rendering): the per-view copy
//! (scroll) view over `scrollback ++ frame`, the `/` search overlay state,
//! cluster broadcast toggling and bookmark naming/cycling. Everything here is
//! deterministic and unit-tested; `app` wires keys and RPCs onto it and
//! `canvas` renders it.

use tadd_proto::{Bookmark, CellDto, Frame, PaneInfo, SearchMatch, SearchResult};

use crate::layout::clusters_default;
use crate::render::RowMark;

/// Max result rows visible in the search overlay.
pub const SEARCH_MAX_VISIBLE: usize = 12;

pub fn blank_cell() -> CellDto {
    CellDto { ch: " ".into(), fg: 0, bg: 0, a: 0 }
}

fn pad_line(line: &[CellDto], cols: usize) -> Vec<CellDto> {
    let mut out = Vec::with_capacity(cols);
    out.extend(line.iter().take(cols).cloned());
    while out.len() < cols {
        out.push(blank_cell());
    }
    out
}

/// `scrollback ++ screen rows`, each row padded/truncated to `frame.cols`.
pub fn snapshot_lines(scrollback: &[Vec<CellDto>], frame: &Frame) -> Vec<Vec<CellDto>> {
    let cols = frame.cols as usize;
    let rows = frame.rows as usize;
    let mut out: Vec<Vec<CellDto>> = Vec::with_capacity(scrollback.len() + rows);
    for line in scrollback {
        out.push(pad_line(line, cols));
    }
    for r in 0..rows {
        let start = r * cols;
        let mut line = Vec::with_capacity(cols);
        for c in 0..cols {
            line.push(frame.cells.get(start + c).cloned().unwrap_or_else(blank_cell));
        }
        out.push(line);
    }
    out
}

/// Offset that centers `line` in a window of `rows` lines, clamped to the
/// scrollable range `0..=total.saturating_sub(rows)`.
pub fn jump_offset(line: usize, rows: usize, total: usize) -> usize {
    line.saturating_sub(rows / 2).min(total.saturating_sub(rows))
}

/// Text selection in absolute `(line, col)` coordinates of the captured
/// snapshot (`scrollback ++ screen`), so scrolling never shifts the selected
/// text and `anchor`/`head` are independent of the viewport offset.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Selection {
    pub anchor: (usize, usize),
    pub head: (usize, usize),
}

/// Copy/scroll view over one pane's `lines`.
#[derive(Debug, Clone, PartialEq)]
pub struct CopyView {
    pub pane: u32,
    pub cols: u16,
    pub rows: u16,
    pub lines: Vec<Vec<CellDto>>,
    pub offset: usize,
    pub highlight: Option<usize>,
    pub selection: Option<Selection>,
}

impl CopyView {
    /// Fresh copy view at the bottom (the live screen is the last `rows` lines).
    pub fn new(pane: u32, cols: u16, rows: u16, lines: Vec<Vec<CellDto>>) -> CopyView {
        let offset = lines.len().saturating_sub(rows as usize);
        CopyView { pane, cols, rows, lines, offset, highlight: None, selection: None }
    }

    /// Build from a snapshot scrollback + visible frame.
    pub fn from_snapshot(pane: u32, scrollback: &[Vec<CellDto>], frame: &Frame) -> CopyView {
        let lines = snapshot_lines(scrollback, frame);
        CopyView::new(pane, frame.cols, frame.rows, lines)
    }

    /// S8: replace the content from a fresh snapshot (after a pane resize /
    /// reflow) while keeping the scroll offset clamped to the new range. The
    /// old selection/highlight are stale after a geometry change and cleared;
    /// the scroll view itself stays open.
    pub fn refresh_from_snapshot(&mut self, scrollback: &[Vec<CellDto>], frame: &Frame) {
        let old_offset = self.offset;
        self.lines = snapshot_lines(scrollback, frame);
        self.cols = frame.cols;
        self.rows = frame.rows;
        self.highlight = None;
        self.selection = None;
        self.set_offset(old_offset);
    }

    pub fn total(&self) -> usize {
        self.lines.len()
    }

    pub fn rows_usize(&self) -> usize {
        self.rows as usize
    }

    pub fn max_offset(&self) -> usize {
        self.lines.len().saturating_sub(self.rows as usize)
    }

    /// 1-based index of the top visible line (for the `[SCROLL top/total]` label).
    pub fn top_line(&self) -> usize {
        self.offset + 1
    }

    pub fn set_offset(&mut self, o: usize) {
        self.offset = o.min(self.max_offset());
    }

    /// Scroll by `delta` lines; positive moves towards newer output (down).
    pub fn scroll(&mut self, delta: i32) {
        let max = self.max_offset() as i64;
        let o = (self.offset as i64 + delta as i64).clamp(0, max);
        self.offset = o as usize;
    }

    /// Page by `rows - 1` lines; positive = down.
    pub fn page(&mut self, delta: i32) {
        let step = self.rows_usize().saturating_sub(1).max(1) as i32;
        self.scroll(delta.saturating_mul(step));
    }

    pub fn to_top(&mut self) {
        self.offset = 0;
    }

    pub fn to_bottom(&mut self) {
        self.offset = self.max_offset();
    }

    /// Center `line` and highlight it.
    pub fn jump_to_line(&mut self, line: usize) {
        self.offset = jump_offset(line, self.rows as usize, self.lines.len());
        self.highlight = Some(line);
    }

    /// Rows currently visible, length <= rows.
    pub fn visible(&self) -> &[Vec<CellDto>] {
        let end = (self.offset + self.rows as usize).min(self.lines.len());
        if self.offset >= self.lines.len() {
            return &[];
        }
        &self.lines[self.offset..end]
    }

    /// Highlight row index relative to the viewport (if visible).
    pub fn visible_highlight(&self) -> Option<usize> {
        let h = self.highlight?;
        let r = h.checked_sub(self.offset)?;
        if r < self.rows as usize {
            Some(r)
        } else {
            None
        }
    }

    // ---- selection (absolute snapshot coordinates) ----

    /// Convert a viewport cell `(row, col)` to absolute snapshot `(line, col)`.
    pub fn view_to_abs(&self, row: usize, col: usize) -> (usize, usize) {
        let max_line = self.lines.len().saturating_sub(1);
        let line = (self.offset + row).min(max_line);
        let c = col.min(self.cols.saturating_sub(1) as usize);
        (line, c)
    }

    /// Start a drag selection at viewport cell `(row, col)`.
    pub fn begin_selection(&mut self, row: usize, col: usize) {
        let p = self.view_to_abs(row, col);
        self.selection = Some(Selection { anchor: p, head: p });
    }

    /// Extend the active drag selection to viewport cell `(row, col)`.
    pub fn update_selection(&mut self, row: usize, col: usize) {
        let p = self.view_to_abs(row, col);
        if let Some(sel) = self.selection.as_mut() {
            sel.head = p;
        }
    }

    pub fn clear_selection(&mut self) {
        self.selection = None;
    }

    /// Normalized selection bounds `(start, end)` inclusive in absolute coords.
    pub fn selection_bounds(&self) -> Option<((usize, usize), (usize, usize))> {
        let s = self.selection?;
        if self.lines.is_empty() {
            return None;
        }
        if s.anchor <= s.head {
            Some((s.anchor, s.head))
        } else {
            Some((s.head, s.anchor))
        }
    }

    /// Selected column span `(col0 inclusive, col1 exclusive)` on absolute line.
    pub fn selection_cols_at(&self, line: usize) -> Option<(usize, usize)> {
        let ((sl, sc), (el, ec)) = self.selection_bounds()?;
        if line < sl || line > el || line >= self.lines.len() {
            return None;
        }
        let cols = self.cols as usize;
        let c0 = if line == sl { sc.min(cols) } else { 0 };
        let c1 = if line == el { (ec + 1).min(cols) } else { cols };
        if c0 >= c1 {
            return None;
        }
        Some((c0, c1))
    }

    /// Highlight row marks for the visible window (selection color `color`).
    pub fn row_marks(&self, color: u32) -> Vec<RowMark> {
        let mut out = Vec::new();
        if self.selection.is_none() {
            return out;
        }
        for vr in 0..self.rows as usize {
            let line = self.offset + vr;
            if let Some((c0, c1)) = self.selection_cols_at(line) {
                out.push(RowMark { row: vr, col0: c0, col1: c1, color });
            }
        }
        out
    }

    /// Plain text of the selection, lines joined with `\n`, trailing blanks
    /// trimmed per line. Empty when there is no selection.
    pub fn selected_text(&self) -> String {
        let Some(((sl, sc), (el, ec))) = self.selection_bounds() else {
            return String::new();
        };
        let cols = self.cols as usize;
        let last = el.min(self.lines.len().saturating_sub(1));
        let mut out = String::new();
        let mut first = true;
        for line_idx in sl..=last {
            let line = &self.lines[line_idx];
            let c0 = if line_idx == sl { sc.min(cols) } else { 0 };
            let c1 = if line_idx == el { (ec + 1).min(cols) } else { cols };
            let mut row = String::new();
            let mut c = c0;
            while c < c1 && c < line.len() {
                let cell = &line[c];
                if cell.a & tadd_vt::attrs::WIDE_CONT == 0 {
                    row.push_str(&cell.ch);
                }
                c += 1;
            }
            if !first {
                out.push('\n');
            }
            first = false;
            out.push_str(row.trim_end());
        }
        out
    }

    /// Cache-busting sequence for the synthetic frame (offset, highlight and
    /// selection feed the canvas body cache key).
    pub fn frame_seq(&self) -> u64 {
        let hl = self.highlight.map(|h| h as u64 + 1).unwrap_or(0) & 0xfff_ffff;
        let mut h = 0xcbf2_9ce4_8422_2325u64;
        let mut mix = |v: u64| {
            h ^= v;
            h = h.wrapping_mul(0x0000_0100_0000_01b3);
        };
        mix(self.offset as u64);
        mix(hl);
        match self.selection {
            Some(sel) => {
                mix(1);
                mix(sel.anchor.0 as u64);
                mix(sel.anchor.1 as u64);
                mix(sel.head.0 as u64);
                mix(sel.head.1 as u64);
            }
            None => mix(0),
        }
        let _ = hl;
        0x8000_0000_0000_0000 | ((self.offset as u64 & 0xff_ffff) << 32) | (h & 0xffff_ffff)
    }

    /// Synthetic frame of the visible window; cursor always hidden.
    pub fn to_frame(&self) -> Frame {
        let cols = self.cols as usize;
        let rows = self.rows as usize;
        let mut cells = Vec::with_capacity(cols * rows);
        for r in 0..rows {
            match self.lines.get(self.offset + r) {
                Some(line) => {
                    for c in 0..cols {
                        cells.push(line.get(c).cloned().unwrap_or_else(blank_cell));
                    }
                }
                None => {
                    for _ in 0..cols {
                        cells.push(blank_cell());
                    }
                }
            }
        }
        // Cache key discriminator: high bit marks the copy view; offset,
        // highlight and selection feed the body cache key.
        let seq = self.frame_seq();
        Frame {
            session: String::new(),
            pane: self.pane,
            cols: self.cols,
            rows: self.rows,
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
            seq,
            scrollback_len: 0,
            cells,
        }
    }
}

/// Rectangular selection on a pane's LIVE screen in pane-local cell
/// coordinates `(row, col)`. Both anchor and head are inclusive corners;
/// `bounds` normalizes them into a rectangle.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LiveSelection {
    pub pane: u32,
    pub anchor: (usize, usize),
    pub head: (usize, usize),
}

impl LiveSelection {
    pub fn new(pane: u32, row: usize, col: usize) -> LiveSelection {
        LiveSelection { pane, anchor: (row, col), head: (row, col) }
    }

    pub fn update(&mut self, row: usize, col: usize) {
        self.head = (row, col);
    }

    /// Normalized inclusive rectangle `(r0, c0, r1, c1)`.
    pub fn rect(&self) -> (usize, usize, usize, usize) {
        let (ar, ac) = self.anchor;
        let (hr, hc) = self.head;
        (ar.min(hr), ac.min(hc), ar.max(hr), ac.max(hc))
    }

    /// Whether cell `(row, col)` lies inside the rectangle.
    pub fn contains(&self, row: usize, col: usize) -> bool {
        let (r0, c0, r1, c1) = self.rect();
        row >= r0 && row <= r1 && col >= c0 && col <= c1
    }

    /// Half-open column span `(col0, col1)` on rectangle row `row`, clipped to
    /// `cols`; `None` when `row` is outside the rectangle.
    pub fn row_cols(&self, row: usize, cols: usize) -> Option<(usize, usize)> {
        let (r0, c0, r1, c1) = self.rect();
        if row < r0 || row > r1 || cols == 0 {
            return None;
        }
        let lo = c0.min(cols);
        let hi = (c1 + 1).min(cols);
        if lo >= hi {
            None
        } else {
            Some((lo, hi))
        }
    }

    /// Highlight marks over the full live frame (selection color `color`).
    pub fn row_marks(&self, color: u32, rows: usize, cols: usize) -> Vec<RowMark> {
        let mut out = Vec::new();
        let (r0, _, r1, _) = self.rect();
        if rows == 0 || cols == 0 || r0 >= rows {
            return out;
        }
        for r in r0..=r1.min(rows - 1) {
            if let Some((col0, col1)) = self.row_cols(r, cols) {
                out.push(RowMark { row: r, col0, col1, color });
            }
        }
        out
    }

    /// Plain text of the rectangle from `frame`: each row's cells in the
    /// selected column span (wide continuations skipped), trailing blanks
    /// trimmed, rows joined with `\n`.
    pub fn selected_text(&self, frame: &Frame) -> String {
        let rows = frame.rows as usize;
        let cols = frame.cols as usize;
        let (r0, c0, r1, c1) = self.rect();
        if rows == 0 || cols == 0 || r0 >= rows || c0 >= cols {
            return String::new();
        }
        let r1 = r1.min(rows - 1);
        let c1 = c1.min(cols - 1);
        let mut out = String::new();
        for r in r0..=r1 {
            let mut line = String::new();
            for c in c0..=c1 {
                if let Some(cell) = frame.cells.get(r * cols + c) {
                    if cell.a & tadd_vt::attrs::WIDE_CONT == 0 {
                        line.push_str(&cell.ch);
                    }
                }
            }
            if r > r0 {
                out.push('\n');
            }
            out.push_str(line.trim_end());
        }
        out
    }
}

/// Bottom hint line for the scroll/copy view.
pub fn scroll_status_line(cv: &CopyView) -> String {
    let sel = match cv.selection_bounds() {
        Some(((sl, sc), (el, ec))) => format!(" · sel {}:{}-{}:{}", sl, sc, el, ec),
        None => String::new(),
    };
    format!(
        "SCROLL #{} {}/{} · j/k ↑↓ scroll · PgUp/PgDn · g/G · drag select · y/Ctrl+Shift+C copy · Esc clear/exit · q{}",
        cv.pane,
        cv.top_line(),
        cv.total(),
        sel
    )
}

// ---------------------------------------------------------------- search overlay

#[derive(Debug, Clone, Default)]
pub struct SearchOverlay {
    pub query: String,
    /// true = typing the query; false = browsing results.
    pub input: bool,
    pub results: Option<SearchResult>,
    pub selected: usize,
    pub list_offset: usize,
    pub message: Option<String>,
}

impl SearchOverlay {
    pub fn new() -> SearchOverlay {
        SearchOverlay { input: true, ..Default::default() }
    }

    pub fn typed(&mut self, ch: char) {
        if self.input && !ch.is_control() {
            self.query.push(ch);
        }
    }

    pub fn backspace(&mut self) {
        if self.input {
            self.query.pop();
        }
    }

    pub fn is_empty_query(&self) -> bool {
        self.query.trim().is_empty()
    }

    /// Enter on an empty query (or a 0-match result): show `no matches`.
    pub fn set_no_matches(&mut self) {
        self.input = false;
        self.results = None;
        self.selected = 0;
        self.list_offset = 0;
        self.message = Some("no matches".to_string());
    }

    pub fn set_results(&mut self, res: SearchResult) {
        self.input = false;
        self.selected = 0;
        self.list_offset = 0;
        if res.matches.is_empty() {
            self.results = Some(res);
            self.message = Some("no matches".to_string());
        } else {
            self.results = Some(res);
            self.message = None;
        }
    }

    pub fn matches(&self) -> &[SearchMatch] {
        self.results.as_ref().map(|r| r.matches.as_slice()).unwrap_or(&[])
    }

    /// Move the selection by `delta`, keeping it in range and on screen.
    pub fn move_selection(&mut self, delta: i32) {
        let len = self.matches().len();
        if len == 0 {
            self.selected = 0;
            self.list_offset = 0;
            return;
        }
        let s = (self.selected as i64 + delta as i64).clamp(0, len as i64 - 1) as usize;
        self.selected = s;
        if s < self.list_offset {
            self.list_offset = s;
        }
        if s >= self.list_offset + SEARCH_MAX_VISIBLE {
            self.list_offset = s + 1 - SEARCH_MAX_VISIBLE;
        }
        let max_off = len.saturating_sub(SEARCH_MAX_VISIBLE);
        self.list_offset = self.list_offset.min(max_off);
    }

    pub fn selected_match(&self) -> Option<&SearchMatch> {
        self.matches().get(self.selected)
    }

    /// Visible slice `(start, end)` of the match list (at most 12 rows).
    pub fn visible_range(&self) -> (usize, usize) {
        let len = self.matches().len();
        let start = self.list_offset.min(len);
        let end = (start + SEARCH_MAX_VISIBLE).min(len);
        (start, end)
    }

    /// Footer `matches K / total T` once a search result exists.
    pub fn footer(&self) -> Option<String> {
        self.results.as_ref().map(search_footer)
    }
}

pub fn search_footer(res: &SearchResult) -> String {
    format!("matches {} / total {}", res.matches.len(), res.total)
}

/// One result row: `<pane>#<line> <text>`, text trimmed and truncated.
pub fn format_match(m: &SearchMatch, max_chars: usize) -> String {
    let text = m.text.trim();
    let prefix = format!("{}#{} ", m.pane, m.line);
    let avail = max_chars.saturating_sub(prefix.chars().count());
    let body: String = if text.chars().count() <= avail {
        text.to_string()
    } else if avail == 0 {
        String::new()
    } else {
        let mut s: String = text.chars().take(avail.saturating_sub(1)).collect();
        s.push('…');
        s
    };
    format!("{prefix}{body}")
}

// ---------------------------------------------------------------- broadcast

/// Cluster (connected component) of `pane` as sorted ids; a lone pane is itself.
pub fn cluster_panes_for(panes: &[PaneInfo], pane: u32) -> Vec<u32> {
    for c in clusters_default(panes) {
        if c.panes.contains(&pane) {
            return c.panes;
        }
    }
    vec![pane]
}

/// Toggle the focused pane's cluster in the broadcast set: if every pane of
/// the cluster is already in `current` -> remove them, else add them (union).
/// Returns `None` when there is no valid focus.
pub fn toggle_cluster_broadcast(
    panes: &[PaneInfo],
    focus: Option<u32>,
    current: &[u32],
) -> Option<Vec<u32>> {
    let f = focus?;
    if !panes.iter().any(|p| p.id == f) {
        return None;
    }
    let cluster = cluster_panes_for(panes, f);
    let all_in = cluster.iter().all(|id| current.contains(id));
    let mut next: Vec<u32> = if all_in {
        current.iter().copied().filter(|id| !cluster.contains(id)).collect()
    } else {
        current.iter().copied().chain(cluster.iter().copied()).collect()
    };
    next.sort_unstable();
    next.dedup();
    Some(next)
}

// ---------------------------------------------------------------- bookmarks

/// Next free bookmark name `b1`, `b2`, ...
pub fn next_bookmark_name(bookmarks: &[Bookmark]) -> String {
    let mut n = 1u32;
    loop {
        let cand = format!("b{n}");
        if !bookmarks.iter().any(|b| b.name == cand) {
            return cand;
        }
        n += 1;
    }
}

/// Next bookmark in cycle order: returns `(next_idx, bookmark)` starting at
/// `idx` (wrapping); `None` when there are no bookmarks.
pub fn cycle_bookmark(bookmarks: &[Bookmark], idx: usize) -> Option<(usize, &Bookmark)> {
    if bookmarks.is_empty() {
        return None;
    }
    let i = idx % bookmarks.len();
    Some(((i + 1) % bookmarks.len(), &bookmarks[i]))
}

/// S6: drop selection state whose coordinates belong to the old pane geometry.
/// `resized` lists pane ids whose geometry changed (`layout::geometry_changes`).
/// Returns `true` when anything was cleared. The scroll view itself stays open
/// (re-entering `[` fetches a fresh snapshot with the daemon-side reflow); only
/// its selection is dropped so stale columns are never highlighted or copied.
pub fn reset_selections_on_resize(
    resized: &[u32],
    live: &mut Option<LiveSelection>,
    scroll: &mut Option<CopyView>,
) -> bool {
    let mut cleared = false;
    if live.map(|s| resized.contains(&s.pane)).unwrap_or(false) {
        *live = None;
        cleared = true;
    }
    if let Some(cv) = scroll.as_mut() {
        if resized.contains(&cv.pane) && cv.selection.is_some() {
            cv.clear_selection();
            cleared = true;
        }
    }
    cleared
}

#[cfg(test)]
mod tests {
    use super::*;
    use tadd_proto::PaneInfo;

    fn cell(ch: &str) -> CellDto {
        CellDto { ch: ch.into(), fg: 1, bg: 2, a: 0 }
    }

    fn line_of(s: &str, cols: usize) -> Vec<CellDto> {
        let mut v: Vec<CellDto> = s.chars().map(|c| cell(&c.to_string())).collect();
        v.resize(cols, blank_cell());
        v
    }

    fn frame_of(pane: u32, cols: u16, rows: u16) -> Frame {
        let mut cells = Vec::new();
        for r in 0..rows as usize {
            for c in 0..cols as usize {
                cells.push(cell(&format!("{}", (r + c) % 10)));
            }
        }
        Frame {
            session: "s".into(),
            pane,
            cols,
            rows,
            cursor: [1, 1],
            cursor_visible: true,
            title: "t".into(),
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
            scrollback_len: 10,
            cells,
        }
    }

    fn pane(id: u32, x: i32, y: i32, cols: u16, rows: u16) -> PaneInfo {
        PaneInfo {
            id,
            x,
            y,
            cols,
            rows,
            title: format!("p{id}"),
            shell: "/bin/sh".into(),
            cwd: None,
            argv: None,
            alive: true,
            exit_code: None,
            attention: false,
            cpu_pct: 0.0,
        }
    }

    fn cv_with(total: usize, rows: usize) -> CopyView {
        let lines = (0..total).map(|i| line_of(&format!("L{i}"), 8)).collect();
        CopyView::new(3, 8, rows as u16, lines)
    }

    // ---- copy view

    #[test]
    fn snapshot_lines_joins_scrollback_and_screen_rows() {
        let sb = vec![line_of("old1", 4), line_of("old2", 4)];
        let f = frame_of(7, 4, 2);
        let lines = snapshot_lines(&sb, &f);
        assert_eq!(lines.len(), 4);
        assert_eq!(lines[0][0].ch, "o");
        assert_eq!(lines[1][3].ch, "2");
        // Screen rows copied from the frame cells.
        assert_eq!(lines[2][0].ch, "0");
        assert_eq!(lines[2][2].ch, "2");
        assert_eq!(lines[3][1].ch, "2"); // frame row 1, col 1 -> (1+1)%10
        // Short scrollback lines are padded to cols; long ones truncated.
        let short = vec![vec![cell("x")]];
        let lines2 = snapshot_lines(&short, &f);
        assert_eq!(lines2[0].len(), 4);
        assert_eq!(lines2[0][1].ch, " ");
        let long = vec![vec![cell("x"); 8]];
        assert_eq!(snapshot_lines(&long, &f)[0].len(), 4);
    }

    #[test]
    fn initial_offset_is_bottom_and_clamps() {
        let cv = cv_with(100, 20);
        assert_eq!(cv.offset, 80);
        assert_eq!(cv.max_offset(), 80);
        assert_eq!(cv.top_line(), 81);
        assert_eq!(cv.total(), 100);
        // Fewer lines than rows -> offset 0, empty window padded to rows.
        let small = cv_with(5, 10);
        assert_eq!(small.offset, 0);
        assert_eq!(small.max_offset(), 0);
        assert_eq!(small.visible().len(), 5);
        let f = small.to_frame();
        assert_eq!(f.rows, 10);
        assert_eq!(f.cells.len(), 10 * 8);
        // Padding cells are blanks.
        assert_eq!(f.cells[9 * 8].ch, " ");
    }

    #[test]
    fn scrolling_clamps_and_pages_by_rows_minus_one() {
        let mut cv = cv_with(100, 20);
        cv.scroll(-1); // Up/k
        assert_eq!(cv.offset, 79);
        cv.scroll(1); // Down/j
        assert_eq!(cv.offset, 80);
        cv.scroll(999);
        assert_eq!(cv.offset, 80, "clamped at bottom");
        cv.scroll(-999);
        assert_eq!(cv.offset, 0, "clamped at top");
        // Page up/down by rows-1 = 19.
        cv.to_bottom();
        cv.page(-1);
        assert_eq!(cv.offset, 61);
        cv.page(-1);
        assert_eq!(cv.offset, 42);
        cv.page(1);
        assert_eq!(cv.offset, 61);
        cv.page(99);
        assert_eq!(cv.offset, 80);
        // Degenerate rows=1: page step is at least 1.
        let mut tiny = cv_with(5, 1);
        tiny.to_top();
        tiny.page(1);
        assert_eq!(tiny.offset, 1);
    }

    #[test]
    fn g_and_capital_g_go_top_and_bottom() {
        let mut cv = cv_with(60, 10);
        assert_eq!(cv.offset, 50);
        cv.to_top();
        assert_eq!(cv.offset, 0);
        assert_eq!(cv.visible().len(), 10);
        assert_eq!(cv.visible()[0][1].ch, "0"); // L0
        cv.to_bottom();
        assert_eq!(cv.offset, 50);
        assert_eq!(cv.visible()[9][2].ch, "9"); // L59
    }

    #[test]
    fn visible_window_follows_offset() {
        let mut cv = cv_with(30, 5);
        cv.to_top();
        let v = cv.visible();
        assert_eq!(v.len(), 5);
        assert_eq!(v[0][1].ch, "0");
        assert_eq!(v[4][1].ch, "4");
        cv.scroll(3);
        assert_eq!(cv.visible()[0][1].ch, "3");
        // Synthetic frame matches the window and has the cursor hidden.
        let f = cv.to_frame();
        assert!(!f.cursor_visible);
        assert_eq!(f.pane, 3);
        assert_eq!(f.cells[0].ch, "L");
        assert_eq!(f.cells[1].ch, "3");
    }

    #[test]
    fn jump_centers_line_and_clamps() {
        assert_eq!(jump_offset(0, 20, 100), 0);
        assert_eq!(jump_offset(50, 20, 100), 40);
        assert_eq!(jump_offset(95, 20, 100), 80, "clamped at bottom");
        assert_eq!(jump_offset(5, 20, 10), 0, "total < rows");
        assert_eq!(jump_offset(3, 5, 5), 0);
        let mut cv = cv_with(100, 20);
        cv.jump_to_line(50);
        assert_eq!(cv.offset, 40);
        assert_eq!(cv.highlight, Some(50));
        assert_eq!(cv.visible_highlight(), Some(10));
        assert_eq!(cv.visible()[10][1].ch, "5"); // L50 is 11 cells wide? first digit '5'
        cv.jump_to_line(2);
        assert_eq!(cv.highlight, Some(2));
        assert_eq!(cv.visible_highlight(), Some(2));
        // Highlight scrolled out of view -> None.
        cv.scroll(10);
        assert_eq!(cv.visible_highlight(), None);
    }

    #[test]
    fn scroll_status_line_has_counts_and_hints() {
        let mut cv = cv_with(50, 10);
        let s = scroll_status_line(&cv);
        assert!(s.contains("SCROLL #3"), "{s}");
        assert!(s.contains("41/50"), "{s}");
        assert!(s.contains("drag select"), "{s}");
        assert!(s.contains("y/Ctrl+Shift+C copy"), "{s}");
        assert!(s.contains("Esc clear/exit"), "{s}");
        cv.to_top();
        assert!(scroll_status_line(&cv).contains("1/50"));
        cv.begin_selection(0, 0);
        cv.update_selection(0, 2);
        assert!(scroll_status_line(&cv).contains("sel 0:0-0:2"), "{}", scroll_status_line(&cv));
    }

    // ---- S4: selection geometry + text extraction

    #[test]
    fn selection_drag_geometry_and_text() {
        let mut cv = cv_with(100, 20);
        assert_eq!(cv.offset, 80);
        cv.begin_selection(2, 0); // abs line 82, col 0
        assert_eq!(cv.selection.unwrap().anchor, (82, 0));
        assert_eq!(cv.selected_text(), "L", "a fresh drag selects one cell");
        cv.update_selection(3, 2); // abs line 83, col 2
        assert_eq!(cv.selection.unwrap().head, (83, 2));
        assert_eq!(cv.selection_bounds(), Some(((82, 0), (83, 2))));
        assert_eq!(cv.selected_text(), "L82\nL83");
        // Trailing blanks are trimmed, columns on the last line are inclusive.
        cv.update_selection(3, 0);
        assert_eq!(cv.selected_text(), "L82\nL");
        // Reversed drag normalizes to the same range/text.
        cv.begin_selection(3, 2);
        cv.update_selection(2, 0);
        let (a, b) = cv.selection_bounds().unwrap();
        assert_eq!((a, b), ((82, 0), (83, 2)));
        assert_eq!(cv.selected_text(), "L82\nL83");
        // Single-cell selection.
        cv.clear_selection();
        assert_eq!(cv.selected_text(), "");
        assert!(cv.row_marks(0x123456).is_empty());
        cv.begin_selection(0, 1); // abs 80 col 1 -> '8'
        assert_eq!(cv.selected_text(), "8");
        assert_eq!(cv.selection_cols_at(80), Some((1, 2)));
        assert_eq!(cv.selection_cols_at(81), None);
        // Out-of-range columns clamp to the grid.
        cv.update_selection(0, 999);
        assert_eq!(cv.selection.unwrap().head.1, cv.cols as usize - 1);
        assert_eq!(cv.selected_text(), "80");
    }

    #[test]
    fn selection_marks_and_scroll_keep_selected_text() {
        let mut cv = cv_with(100, 20);
        assert_eq!(cv.offset, 80);
        cv.begin_selection(2, 0); // abs 82
        cv.update_selection(3, 4); // abs 83
        let before_text = cv.selected_text();
        let marks = cv.row_marks(0xabcdef);
        assert_eq!(marks.len(), 2);
        assert_eq!((marks[0].row, marks[0].col0, marks[0].col1, marks[0].color), (2, 0, 8, 0xabcdef));
        assert_eq!((marks[1].row, marks[1].col0, marks[1].col1), (3, 0, 5));
        let seq_sel = cv.frame_seq();
        // Scrolling moves the viewport only: selected lines and text stay fixed.
        cv.scroll(-30);
        assert_eq!(cv.offset, 50);
        assert_eq!(cv.selected_text(), before_text);
        assert_eq!(cv.selection.unwrap().anchor, (82, 0));
        let marks2 = cv.row_marks(0xabcdef);
        // abs line 82 is now at view row 32, outside the 20-row viewport.
        assert!(marks2.is_empty(), "selection scrolled out of view");
        cv.scroll(20);
        assert_eq!(cv.offset, 70);
        let marks3 = cv.row_marks(0xabcdef);
        assert_eq!(marks3.len(), 2);
        assert_eq!((marks3[0].row, marks3[1].row), (12, 13));
        // Moving the selection changes the cache key; scrolling changes it too.
        let seq_after_scroll = cv.frame_seq();
        assert_ne!(seq_sel, seq_after_scroll);
        cv.update_selection(3, 1);
        assert_ne!(seq_after_scroll, cv.frame_seq());
        // Clearing restores no marks and the pre-selection seq difference.
        cv.clear_selection();
        assert!(cv.row_marks(0).is_empty());
        assert_eq!(cv.selected_text(), "");
        // Selection of blank lines yields empty text.
        let mut blank = CopyView::new(0, 4, 2, vec![vec![blank_cell(); 4]; 2]);
        blank.begin_selection(0, 0);
        blank.update_selection(1, 3);
        assert_eq!(blank.selected_text(), "\n");
    }

    // ---- search overlay

    fn m(pane: u32, line: u32, text: &str) -> SearchMatch {
        SearchMatch { pane, line, text: text.into(), scrollback: true }
    }

    #[test]
    fn search_overlay_typing_and_backspace() {
        let mut o = SearchOverlay::new();
        assert!(o.input);
        for c in "чебурек".chars() {
            o.typed(c);
        }
        assert_eq!(o.query, "чебурек");
        o.typed('\n'); // control chars ignored (Enter is handled by the app)
        assert_eq!(o.query, "чебурек");
        o.backspace();
        assert_eq!(o.query, "чебуре");
        assert!(!o.is_empty_query());
        for _ in 0..20 {
            o.backspace();
        }
        assert_eq!(o.query, "");
        assert!(o.is_empty_query());
        assert!(o.footer().is_none());
    }

    #[test]
    fn search_overlay_results_selection_and_visible_window() {
        let mut o = SearchOverlay::new();
        let res = SearchResult {
            matches: (0..30).map(|i| m(i % 3, i, &format!("hit-{i}"))).collect(),
            total: 42,
        };
        o.set_results(res);
        assert!(!o.input);
        assert!(o.message.is_none());
        assert_eq!(o.matches().len(), 30);
        assert_eq!(o.selected, 0);
        assert_eq!(o.visible_range(), (0, 12));
        assert_eq!(o.footer().as_deref(), Some("matches 30 / total 42"));
        assert_eq!(o.selected_match().unwrap().line, 0);
        // j / Down moves down, k / Up moves up, clamped.
        o.move_selection(1);
        assert_eq!(o.selected, 1);
        o.move_selection(-1);
        o.move_selection(-1);
        assert_eq!(o.selected, 0);
        // Walking past the 12-row window scrolls the list.
        for _ in 0..15 {
            o.move_selection(1);
        }
        assert_eq!(o.selected, 15);
        assert_eq!(o.visible_range(), (4, 16));
        assert!(o.visible_range().1 - o.visible_range().0 <= SEARCH_MAX_VISIBLE);
        o.move_selection(999);
        assert_eq!(o.selected, 29);
        assert_eq!(o.visible_range(), (18, 30));
        assert_eq!(o.selected_match().unwrap().line, 29);
    }

    #[test]
    fn search_overlay_no_matches_and_empty_query() {
        let mut o = SearchOverlay::new();
        o.set_no_matches();
        assert_eq!(o.message.as_deref(), Some("no matches"));
        assert!(!o.input);
        assert!(o.matches().is_empty());
        assert!(o.selected_match().is_none());
        let mut o2 = SearchOverlay::new();
        o2.set_results(SearchResult { matches: vec![], total: 0 });
        assert_eq!(o2.message.as_deref(), Some("no matches"));
        assert_eq!(o2.footer().as_deref(), Some("matches 0 / total 0"));
        // No results -> selection move is a no-op.
        o2.move_selection(2);
        assert_eq!(o2.selected, 0);
    }

    #[test]
    fn search_row_format_and_truncation() {
        let mm = m(7, 123, "  hello world  ");
        assert_eq!(format_match(&mm, 80), "7#123 hello world");
        let long = m(0, 5, &"x".repeat(100));
        let s = format_match(&long, 20);
        assert!(s.starts_with("0#5 "), "{s}");
        assert_eq!(s.chars().count(), 20);
        assert!(s.ends_with('…'));
        // Prefix alone fits: body empty.
        let s2 = format_match(&m(12, 1000, "text"), 8);
        assert_eq!(s2, "12#1000 ");
    }

    #[test]
    fn search_overlay_jump_math_matches_spec() {
        // The app computes: jump_offset(line, rows, total) == clamp(line - rows/2, 0, total-rows).
        let (line, rows, total) = (60usize, 20usize, 120usize);
        let got = jump_offset(line, rows, total);
        let expect = line
            .saturating_sub(rows / 2)
            .max(0)
            .min(total.saturating_sub(rows));
        assert_eq!(got, expect);
        assert_eq!(got, 50);
    }

    // ---- broadcast cluster toggle

    #[test]
    fn cluster_toggle_adds_union_and_removes() {
        // Panes 0 and 1 are a cluster (1-cell gap); pane 2 is far away.
        let panes = vec![pane(0, 0, 0, 20, 8), pane(1, 22, 0, 20, 8), pane(2, 200, 0, 20, 8)];
        assert_eq!(cluster_panes_for(&panes, 0), vec![0, 1]);
        assert_eq!(cluster_panes_for(&panes, 1), vec![0, 1]);
        assert_eq!(cluster_panes_for(&panes, 2), vec![2]);
        // Empty broadcast -> add the cluster.
        assert_eq!(toggle_cluster_broadcast(&panes, Some(0), &[]), Some(vec![0, 1]));
        // Partial membership -> union.
        assert_eq!(toggle_cluster_broadcast(&panes, Some(0), &[0]), Some(vec![0, 1]));
        assert_eq!(toggle_cluster_broadcast(&panes, Some(1), &[2]), Some(vec![0, 1, 2]));
        // All cluster panes already broadcast -> remove them, keep others.
        assert_eq!(toggle_cluster_broadcast(&panes, Some(0), &[0, 1, 2]), Some(vec![2]));
        assert_eq!(toggle_cluster_broadcast(&panes, Some(0), &[0, 1]), Some(vec![]));
        // Singleton cluster toggles itself.
        assert_eq!(toggle_cluster_broadcast(&panes, Some(2), &[]), Some(vec![2]));
        assert_eq!(toggle_cluster_broadcast(&panes, Some(2), &[2, 0]), Some(vec![0]));
        // No focus / stale focus -> None.
        assert_eq!(toggle_cluster_broadcast(&panes, None, &[]), None);
        assert_eq!(toggle_cluster_broadcast(&panes, Some(99), &[]), None);
    }

    // ---- bookmarks

    fn bm(name: &str, x: f32) -> Bookmark {
        Bookmark { name: name.into(), x, y: 0.0, zoom: 1.0 }
    }

    #[test]
    fn bookmark_names_use_next_free_bn() {
        assert_eq!(next_bookmark_name(&[]), "b1");
        assert_eq!(next_bookmark_name(&[bm("b1", 0.0)]), "b2");
        assert_eq!(next_bookmark_name(&[bm("b2", 0.0)]), "b1");
        assert_eq!(next_bookmark_name(&[bm("b1", 0.0), bm("b2", 0.0), bm("home", 0.0)]), "b3");
        // Gaps are filled first.
        assert_eq!(next_bookmark_name(&[bm("b1", 0.0), bm("b3", 0.0)]), "b2");
    }

    #[test]
    fn bookmark_cycle_wraps_and_handles_empty() {
        let bs = vec![bm("b1", 1.0), bm("b2", 2.0), bm("b3", 3.0)];
        assert_eq!(cycle_bookmark(&[], 0), None);
        let (i, b) = cycle_bookmark(&bs, 0).unwrap();
        assert_eq!((i, b.name.as_str(), b.x), (1, "b1", 1.0));
        let (i, b) = cycle_bookmark(&bs, 1).unwrap();
        assert_eq!((i, b.name.as_str()), (2, "b2"));
        let (i, b) = cycle_bookmark(&bs, 2).unwrap();
        assert_eq!((i, b.name.as_str()), (0, "b3"));
        // Out-of-range index wraps.
        let (i, b) = cycle_bookmark(&bs, 7).unwrap();
        assert_eq!((i, b.name.as_str()), (2, "b2"));
        // One bookmark cycles onto itself.
        let one = vec![bm("b1", 1.0)];
        assert_eq!(cycle_bookmark(&one, 0).map(|(i, b)| (i, b.name.as_str())), Some((0, "b1")));
    }

    // ---- live-screen rectangular selection

    fn grid_frame(rows: u16, cols: u16, lines: &[&str]) -> Frame {
        let mut cells = Vec::new();
        for r in 0..rows as usize {
            let line: Vec<char> = lines.get(r).map(|s| s.chars().collect()).unwrap_or_default();
            for c in 0..cols as usize {
                cells.push(cell(&line.get(c).map(|ch| ch.to_string()).unwrap_or_else(|| " ".into())));
            }
        }
        let mut f = frame_of(7, cols, rows);
        f.cells = cells;
        f.links.clear();
        f
    }

    #[test]
    fn live_selection_geometry_normalizes_and_contains() {
        let mut s = LiveSelection::new(3, 5, 8);
        assert_eq!(s.pane, 3);
        assert_eq!(s.rect(), (5, 8, 5, 8));
        assert!(s.contains(5, 8));
        assert!(!s.contains(5, 7));
        // Drag up-left: rectangle normalizes, anchor/head unchanged.
        s.update(2, 4);
        assert_eq!(s.anchor, (5, 8));
        assert_eq!(s.head, (2, 4));
        assert_eq!(s.rect(), (2, 4, 5, 8));
        assert!(s.contains(3, 6));
        assert!(s.contains(2, 4) && s.contains(5, 8));
        assert!(!s.contains(1, 4) && !s.contains(5, 9));
        // Row spans (half-open, clipped to frame width).
        assert_eq!(s.row_cols(1, 20), None);
        assert_eq!(s.row_cols(2, 20), Some((4, 9)));
        assert_eq!(s.row_cols(5, 20), Some((4, 9)));
        assert_eq!(s.row_cols(4, 6), Some((4, 6)));
        assert_eq!(s.row_cols(4, 4), None);
        // Marks cover every row of the rectangle clipped to frame rows.
        let marks = s.row_marks(0xffb000, 4, 10);
        assert_eq!(marks.len(), 2);
        assert_eq!((marks[0].row, marks[0].col0, marks[0].col1), (2, 4, 9));
        assert_eq!((marks[1].row, marks[1].col0, marks[1].col1), (3, 4, 9));
        assert!(s.row_marks(0xffb000, 2, 10).is_empty());
    }

    #[test]
    fn live_selection_text_is_a_rectangle_of_the_current_frame() {
        let f = grid_frame(4, 10, &["LIVE-COPY ", "abcdefghij", "0123456789", "xyz       "]);
        // Single word row 0 cols 0..=8.
        let mut s = LiveSelection::new(7, 0, 0);
        s.update(0, 8);
        assert_eq!(s.selected_text(&f), "LIVE-COPY");
        // Rectangle rows 1..=2 cols 2..=4 (head dragged up-left).
        let mut r = LiveSelection::new(7, 2, 4);
        r.update(1, 2);
        assert_eq!(r.selected_text(&f), "cde\n234");
        // Trailing blanks trimmed per row; leading/global columns preserved.
        let mut t = LiveSelection::new(7, 3, 0);
        t.update(3, 4);
        assert_eq!(t.selected_text(&f), "xyz");
        // Out-of-frame selection yields an empty string, clipped one clamps.
        let far = LiveSelection::new(7, 40, 2);
        assert_eq!(far.selected_text(&f), "");
        let mut clip = LiveSelection::new(7, 0, 8);
        clip.update(1, 30);
        assert_eq!(clip.selected_text(&f), "Y\nij");
    }

    // ---- S6: selection reset on layout/resize change

    #[test]
    fn reset_selections_on_resize_clears_only_affected_panes() {
        let mut live = Some(LiveSelection::new(1, 0, 2));
        let mut cv = cv_with(20, 5);
        cv.begin_selection(1, 0);
        cv.update_selection(1, 3);
        assert!(cv.selection.is_some());
        let mut scroll = Some(cv);

        // A resize of another pane leaves both selections alone.
        assert!(!reset_selections_on_resize(&[0], &mut live, &mut scroll));
        assert!(live.is_some());
        assert!(scroll.as_ref().unwrap().selection.is_some());

        // Resizing the live-selected pane drops the live selection only.
        assert!(reset_selections_on_resize(&[1], &mut live, &mut scroll));
        assert!(live.is_none());
        assert!(scroll.as_ref().unwrap().selection.is_some());

        // Resizing the scroll-view pane clears its selection and keeps the
        // scroll view open (offset/lines intact); a live selection on another
        // pane survives.
        let mut live = Some(LiveSelection::new(1, 2, 1));
        let before_offset = scroll.as_ref().unwrap().offset;
        let before_total = scroll.as_ref().unwrap().total();
        // pane id of `cv_with` is 3.
        assert!(reset_selections_on_resize(&[3], &mut live, &mut scroll));
        assert!(live.is_some(), "unaffected live selection must be kept");
        let cv = scroll.as_ref().unwrap();
        assert!(cv.selection.is_none(), "scroll selection must be cleared");
        assert_eq!(cv.offset, before_offset);
        assert_eq!(cv.total(), before_total);

        // Idempotent: nothing left to clear once selections are gone.
        assert!(!reset_selections_on_resize(&[3], &mut live, &mut scroll));
    }

    // ---- S8: scroll view refresh after resize/reflow

    #[test]
    fn refresh_from_snapshot_keeps_clamped_offset_and_new_geometry() {
        // Old view: 20 lines of 8 cols, 5 rows visible; offset 12, selection on.
        let old_lines: Vec<Vec<CellDto>> = (0..20)
            .map(|i| line_of(&format!("L{i}"), 8))
            .collect();
        let mut cv = CopyView::new(3, 8, 5, old_lines);
        cv.set_offset(12);
        cv.begin_selection(0, 0);
        cv.update_selection(1, 2);
        cv.highlight = Some(12);
        // Fresh snapshot after widening to 12 cols and shrinking to 4 rows,
        // with only 10 lines total: the old offset 12 clamps to 10-4 = 6.
        let sb: Vec<Vec<CellDto>> = (0..6).map(|i| line_of(&format!("S{i}"), 12)).collect();
        let f = frame_of(3, 12, 4);
        cv.refresh_from_snapshot(&sb, &f);
        assert_eq!((cv.cols, cv.rows), (12, 4));
        assert_eq!(cv.total(), 10);
        assert_eq!(cv.max_offset(), 6);
        assert_eq!(cv.offset, 6, "old offset must clamp to the new max");
        assert!(cv.lines.iter().all(|l| l.len() == 12));
        assert!(cv.selection.is_none() && cv.highlight.is_none());
        assert_eq!(cv.lines[0][0].ch, "S");
        // When content grows, an in-range offset is preserved exactly.
        cv.set_offset(2);
        let sb2: Vec<Vec<CellDto>> = (0..30).map(|i| line_of(&format!("N{i}"), 12)).collect();
        cv.refresh_from_snapshot(&sb2, &f);
        assert_eq!(cv.total(), 34);
        assert_eq!(cv.offset, 2, "in-range offset preserved");
    }
}
