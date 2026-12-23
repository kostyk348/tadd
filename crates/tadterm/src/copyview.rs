//! Pure S2 interaction state (no winit / no rendering): the per-view copy
//! (scroll) view over `scrollback ++ frame`, the `/` search overlay state,
//! cluster broadcast toggling and bookmark naming/cycling. Everything here is
//! deterministic and unit-tested; `app` wires keys and RPCs onto it and
//! `canvas` renders it.

use tadd_proto::{Bookmark, CellDto, Frame, PaneInfo, SearchMatch, SearchResult};

use crate::layout::clusters_default;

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

/// Copy/scroll view over one pane's `lines`.
#[derive(Debug, Clone, PartialEq)]
pub struct CopyView {
    pub pane: u32,
    pub cols: u16,
    pub rows: u16,
    pub lines: Vec<Vec<CellDto>>,
    pub offset: usize,
    pub highlight: Option<usize>,
}

impl CopyView {
    /// Fresh copy view at the bottom (the live screen is the last `rows` lines).
    pub fn new(pane: u32, cols: u16, rows: u16, lines: Vec<Vec<CellDto>>) -> CopyView {
        let offset = lines.len().saturating_sub(rows as usize);
        CopyView { pane, cols, rows, lines, offset, highlight: None }
    }

    /// Build from a snapshot scrollback + visible frame.
    pub fn from_snapshot(pane: u32, scrollback: &[Vec<CellDto>], frame: &Frame) -> CopyView {
        let lines = snapshot_lines(scrollback, frame);
        CopyView::new(pane, frame.cols, frame.rows, lines)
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
        // Cache key discriminator: high bit marks the copy view, then the
        // offset and highlight so scrolling/highlighting re-renders the body.
        let hl = self.highlight.map(|h| h as u64 + 1).unwrap_or(0) & 0xfff_ffff;
        let seq = 0x8000_0000_0000_0000
            | ((self.offset as u64 & 0xffff_ffff) << 20)
            | hl;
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
            seq,
            scrollback_len: 0,
            cells,
        }
    }
}

/// Bottom hint line for the scroll/copy view.
pub fn scroll_status_line(cv: &CopyView) -> String {
    format!(
        "SCROLL #{} {}/{} · j/k ↑↓ scroll · PgUp/PgDn page · g/G top/bottom · q/Esc/Enter exit",
        cv.pane,
        cv.top_line(),
        cv.total()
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
        assert!(s.contains("q/Esc/Enter"), "{s}");
        cv.to_top();
        assert!(scroll_status_line(&cv).contains("1/50"));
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
}
