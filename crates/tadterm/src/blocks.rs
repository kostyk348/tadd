//! Pure S3 state (no winit / no rendering): command-blocks journal overlay,
//! read-only block card, AI explain/fix answer overlay, prompt formatting and
//! the external AI provider process runner (`TADD_AI_CMD`). Everything here is
//! deterministic and unit-tested; `app` wires keys/RPCs onto it and `canvas`
//! renders it.

use std::io::{Read, Write};
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use tadd_proto::{BlockDetail, BlockInfo, BlocksResult};

/// Max block rows visible in the blocks overlay.
pub const BLOCKS_MAX_VISIBLE: usize = 14;
/// Max output lines visible at once in the block card.
pub const CARD_VISIBLE_LINES: usize = 18;
/// Max text lines visible at once in the AI answer overlay.
pub const AI_VISIBLE_LINES: usize = 18;
/// Provider timeout, per spec.
pub const AI_TIMEOUT: Duration = Duration::from_secs(60);
/// Number of trailing output lines sent to the AI provider.
pub const AI_OUTPUT_LINES: usize = 60;

pub const CARD_HINT: &str = "r rerun · e explain · f fix · Esc back";

pub const AI_NO_PROVIDER_HINT: &str = "\
AI provider is not configured.
Set TADD_AI_CMD to a shell command that reads the prompt on stdin and prints the answer on stdout, e.g.:
  TADD_AI_CMD=scripts/fake_ai.sh tadterm
Restart tadterm after setting it (or launch it with the variable set).";

fn truncate_chars(s: &str, max: usize) -> String {
    if max == 0 {
        return String::new();
    }
    if s.chars().count() <= max {
        return s.to_string();
    }
    let mut out: String = s.chars().take(max.saturating_sub(1)).collect();
    out.push('…');
    out
}

/// Compact human duration: `12ms`, `1.5s`, `1m05s`.
pub fn format_duration(ms: u64) -> String {
    if ms < 1000 {
        format!("{ms}ms")
    } else if ms < 60_000 {
        format!("{:.1}s", ms as f64 / 1000.0)
    } else {
        format!("{}m{:02}s", ms / 60_000, (ms % 60_000) / 1000)
    }
}

/// One row of the blocks list: `[pane] id exit·duration cmd`.
/// A running block shows `…` in place of exit·duration.
pub fn format_block_row(b: &BlockInfo, max_chars: usize) -> String {
    let status = if b.running {
        "…".to_string()
    } else {
        let exit = b.exit_code.map(|c| c.to_string()).unwrap_or_else(|| "?".to_string());
        let dur = b.duration_ms.map(format_duration).unwrap_or_else(|| "…".to_string());
        format!("{exit}·{dur}")
    };
    let prefix = format!("[{}] {} {} ", b.pane, b.id, status);
    let cmd = b.cmd.replace(['\n', '\r'], " ");
    let cmd = cmd.trim();
    let cmd = if cmd.is_empty() { "(empty)" } else { cmd };
    let avail = max_chars.saturating_sub(prefix.chars().count());
    format!("{prefix}{}", truncate_chars(cmd, avail))
}

// ---------------------------------------------------------------- blocks overlay

#[derive(Debug, Clone, Default)]
pub struct BlocksOverlay {
    /// Blocks currently listed (the result filtered by `filter`).
    pub blocks: Vec<BlockInfo>,
    /// S8: unfiltered blocks from `blocks.list` (needed to re-apply/clear the filter).
    pub all: Vec<BlockInfo>,
    pub total: usize,
    pub selected: usize,
    pub list_offset: usize,
    /// Error banner text (RPC failure): shown inside the overlay.
    pub error: Option<String>,
    /// S8: substring filter over `cmd`/`id` (case-insensitive).
    pub filter: String,
    /// S8: true while typing the filter (`/`); printable keys edit it.
    pub filter_input: bool,
}

impl BlocksOverlay {
    pub fn from_result(res: BlocksResult) -> BlocksOverlay {
        // Newest first; a live shell prompt also produces an empty running block,
        // so preselect the newest block that actually has a command.
        let selected = res
            .blocks
            .iter()
            .position(|b| !b.cmd.trim().is_empty())
            .unwrap_or(0);
        let list_offset = selected.saturating_sub(BLOCKS_MAX_VISIBLE.saturating_sub(1));
        let all = res.blocks;
        BlocksOverlay {
            blocks: all.clone(),
            all,
            total: res.total,
            selected,
            list_offset,
            error: None,
            filter: String::new(),
            filter_input: false,
        }
    }

    pub fn with_error(msg: impl Into<String>) -> BlocksOverlay {
        BlocksOverlay { error: Some(msg.into()), ..Default::default() }
    }

    pub fn set_error(&mut self, msg: impl Into<String>) {
        self.error = Some(msg.into());
    }

    pub fn clear_error(&mut self) {
        self.error = None;
    }

    pub fn len(&self) -> usize {
        self.blocks.len()
    }

    pub fn is_empty(&self) -> bool {
        self.blocks.is_empty()
    }

    /// Move the selection by `delta`, keeping it in range and on screen.
    pub fn move_selection(&mut self, delta: i32) {
        let len = self.blocks.len();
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
        if s >= self.list_offset + BLOCKS_MAX_VISIBLE {
            self.list_offset = s + 1 - BLOCKS_MAX_VISIBLE;
        }
        let max_off = len.saturating_sub(BLOCKS_MAX_VISIBLE);
        self.list_offset = self.list_offset.min(max_off);
    }

    pub fn to_top(&mut self) {
        self.selected = 0;
        self.list_offset = 0;
    }

    pub fn to_bottom(&mut self) {
        let len = self.blocks.len();
        if len == 0 {
            self.selected = 0;
            self.list_offset = 0;
            return;
        }
        self.selected = len - 1;
        self.list_offset = len.saturating_sub(BLOCKS_MAX_VISIBLE);
    }

    pub fn selected_block(&self) -> Option<&BlockInfo> {
        self.blocks.get(self.selected)
    }

    /// Visible slice `(start, end)` of the block list (at most 14 rows).
    pub fn visible_range(&self) -> (usize, usize) {
        let len = self.blocks.len();
        let start = self.list_offset.min(len);
        let end = (start + BLOCKS_MAX_VISIBLE).min(len);
        (start, end)
    }

    /// S8: enter filter input mode (`/`).
    pub fn start_filter(&mut self) {
        self.filter_input = true;
    }

    /// S8: does block `b` match the substring filter over `cmd`/`id`?
    /// Case-insensitive; an empty filter matches everything.
    pub fn matches_filter(b: &BlockInfo, filter: &str) -> bool {
        if filter.is_empty() {
            return true;
        }
        let f = filter.to_lowercase();
        b.cmd.to_lowercase().contains(&f) || b.id.to_lowercase().contains(&f)
    }

    fn reapply_filter(&mut self) {
        let keep_id = self.selected_block().map(|b| b.id.clone());
        self.blocks = if self.filter.is_empty() {
            self.all.clone()
        } else {
            self.all.iter().filter(|b| Self::matches_filter(b, &self.filter)).cloned().collect()
        };
        if self.blocks.is_empty() {
            self.selected = 0;
            self.list_offset = 0;
            return;
        }
        let sel = keep_id
            .and_then(|id| self.blocks.iter().position(|b| b.id == id))
            .unwrap_or_else(|| {
                if self.filter.is_empty() {
                    self.blocks.iter().position(|b| !b.cmd.trim().is_empty()).unwrap_or(0)
                } else {
                    0
                }
            });
        self.selected = sel;
        let max_off = self.blocks.len().saturating_sub(BLOCKS_MAX_VISIBLE);
        let off = sel.saturating_sub(BLOCKS_MAX_VISIBLE.saturating_sub(1));
        self.list_offset = off.min(max_off);
    }

    /// S8: append one typed character to the filter and re-filter live.
    pub fn filter_typed(&mut self, ch: char) {
        if ch.is_control() {
            return;
        }
        self.filter.push(ch);
        self.reapply_filter();
    }

    /// S8: remove the last filter character.
    pub fn filter_backspace(&mut self) {
        if self.filter.pop().is_some() {
            self.reapply_filter();
        }
    }

    /// S8: clear the filter (Esc in filter) and leave filter input mode; the
    /// overlay stays open with the full list restored.
    pub fn clear_filter(&mut self) {
        self.filter.clear();
        self.filter_input = false;
        self.reapply_filter();
    }

    /// S8: set the filter directly (tests / scripts).
    pub fn set_filter(&mut self, s: &str) {
        self.filter = s.to_string();
        self.reapply_filter();
    }

    /// Footer `blocks K / total T` (+ active filter).
    pub fn footer(&self) -> String {
        if self.filter.is_empty() {
            format!("blocks {} / total {}", self.blocks.len(), self.total)
        } else {
            format!(
                "blocks {} / total {} · filter \"{}\" · Esc clear",
                self.blocks.len(),
                self.total,
                truncate_chars(&self.filter, 32)
            )
        }
    }
}

// ---------------------------------------------------------------- block card

/// Read-only block detail overlay: header + scrollable output + hint line.
#[derive(Debug, Clone)]
pub struct BlockCard {
    pub detail: BlockDetail,
    pub lines: Vec<String>,
    pub offset: usize,
}

impl BlockCard {
    pub fn new(detail: BlockDetail) -> BlockCard {
        let lines = detail.output.lines().map(|l| l.to_string()).collect();
        BlockCard { detail, lines, offset: 0 }
    }

    pub fn header(&self) -> String {
        let i = &self.detail.info;
        let cmd = i.cmd.trim();
        let cmd = if cmd.is_empty() { "(empty)" } else { cmd };
        let exit = if i.running {
            "…".to_string()
        } else {
            i.exit_code.map(|c| c.to_string()).unwrap_or_else(|| "?".to_string())
        };
        let dur = i.duration_ms.map(format_duration).unwrap_or_else(|| "…".to_string());
        let cwd = i.cwd.as_deref().filter(|c| !c.is_empty()).unwrap_or("-");
        format!("#{}  {}  exit={}  {}  {}", i.id, cmd, exit, dur, cwd)
    }

    pub fn hint(&self) -> &'static str {
        CARD_HINT
    }

    pub fn total(&self) -> usize {
        self.lines.len()
    }

    pub fn max_offset(&self) -> usize {
        self.lines.len().saturating_sub(CARD_VISIBLE_LINES)
    }

    pub fn scroll(&mut self, delta: i32) {
        let max = self.max_offset() as i64;
        self.offset = (self.offset as i64 + delta as i64).clamp(0, max) as usize;
    }

    /// Page by `CARD_VISIBLE_LINES - 1` lines; positive = down.
    pub fn page(&mut self, delta: i32) {
        let step = (CARD_VISIBLE_LINES.saturating_sub(1)).max(1) as i32;
        self.scroll(delta.saturating_mul(step));
    }

    pub fn to_top(&mut self) {
        self.offset = 0;
    }

    pub fn to_bottom(&mut self) {
        self.offset = self.max_offset();
    }

    /// 1-based index of the top visible output line.
    pub fn top_line(&self) -> usize {
        self.offset + 1
    }

    pub fn visible(&self) -> &[String] {
        let end = (self.offset + CARD_VISIBLE_LINES).min(self.lines.len());
        if self.offset >= self.lines.len() {
            return &[];
        }
        &self.lines[self.offset..end]
    }
}

// ---------------------------------------------------------------- AI overlay

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AiKind {
    Explain,
    Fix,
}

impl AiKind {
    pub fn label(self) -> &'static str {
        match self {
            AiKind::Explain => "EXPLAIN",
            AiKind::Fix => "FIX",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum AiState {
    /// Provider process is running in the background.
    Thinking,
    /// Answer received; scrollable text.
    Done { text: String },
    /// Provider error / timeout / empty output: error banner.
    Error { message: String },
    /// `TADD_AI_CMD` is unset or empty: hint overlay explaining how to set it.
    NoProvider { hint: String },
}

/// AI answer overlay (explain: scroll + Esc back; fix: Enter runs the first
/// non-empty answer line, Esc cancels).
#[derive(Debug, Clone)]
pub struct AiOverlay {
    pub id: u64,
    pub kind: AiKind,
    pub block: BlockInfo,
    pub state: AiState,
    pub offset: usize,
}

impl AiOverlay {
    pub fn new(id: u64, kind: AiKind, block: BlockInfo) -> AiOverlay {
        AiOverlay { id, kind, block, state: AiState::Thinking, offset: 0 }
    }

    pub fn no_provider(id: u64, kind: AiKind, block: BlockInfo) -> AiOverlay {
        AiOverlay {
            id,
            kind,
            block,
            state: AiState::NoProvider { hint: AI_NO_PROVIDER_HINT.to_string() },
            offset: 0,
        }
    }

    /// Answer lines (`Done`) or hint lines (`NoProvider`); empty otherwise.
    pub fn lines(&self) -> Vec<String> {
        match &self.state {
            AiState::Done { text } => text.lines().map(|l| l.to_string()).collect(),
            AiState::NoProvider { hint } => hint.lines().map(|l| l.to_string()).collect(),
            _ => Vec::new(),
        }
    }

    pub fn is_scrollable(&self) -> bool {
        matches!(self.state, AiState::Done { .. })
    }

    pub fn max_offset(&self) -> usize {
        if !self.is_scrollable() {
            return 0;
        }
        self.lines().len().saturating_sub(AI_VISIBLE_LINES)
    }

    pub fn scroll(&mut self, delta: i32) {
        let max = self.max_offset() as i64;
        self.offset = (self.offset as i64 + delta as i64).clamp(0, max) as usize;
    }

    pub fn page(&mut self, delta: i32) {
        let step = (AI_VISIBLE_LINES.saturating_sub(1)).max(1) as i32;
        self.scroll(delta.saturating_mul(step));
    }

    pub fn to_top(&mut self) {
        self.offset = 0;
    }

    pub fn to_bottom(&mut self) {
        self.offset = self.max_offset();
    }

    /// Visible `(start, end)` index range of [`AiOverlay::lines`].
    pub fn visible_range(&self) -> (usize, usize) {
        let len = self.lines().len();
        let start = self.offset.min(len);
        let end = (start + AI_VISIBLE_LINES).min(len);
        (start, end)
    }

    /// Title line: `EXPLAIN p0-b1 · cmd` (cmd clipped to one line by the renderer).
    pub fn title(&self) -> String {
        let cmd = self.block.cmd.replace(['\n', '\r'], " ");
        let cmd = cmd.trim();
        if cmd.is_empty() {
            format!("{} {}", self.kind.label(), self.block.id)
        } else {
            format!("{} {} · {}", self.kind.label(), self.block.id, cmd)
        }
    }

    pub fn hint(&self) -> &'static str {
        match &self.state {
            AiState::Thinking => "thinking…  ·  Esc cancel",
            AiState::Done { .. } => match self.kind {
                AiKind::Fix => "Enter run · j/k PgUp/PgDn scroll · g/G top/bottom · Esc cancel",
                AiKind::Explain => "j/k PgUp/PgDn scroll · g/G top/bottom · Esc back",
            },
            AiState::Error { .. } => "Esc back",
            AiState::NoProvider { .. } => "Esc back",
        }
    }

    /// For `Fix` in `Done`: first non-empty answer line (the command to run).
    pub fn fix_command(&self) -> Option<String> {
        match &self.state {
            AiState::Done { text } if self.kind == AiKind::Fix => {
                first_nonempty_line(text).map(|s| s.to_string())
            }
            _ => None,
        }
    }
}

/// First non-empty (trimmed) line of an answer, if any.
pub fn first_nonempty_line(answer: &str) -> Option<&str> {
    answer.lines().map(|l| l.trim()).find(|l| !l.is_empty())
}

/// Last `n` lines of `text`, joined by `\n`.
pub fn last_lines(text: &str, n: usize) -> String {
    let lines: Vec<&str> = text.lines().collect();
    let start = lines.len().saturating_sub(n);
    lines[start..].join("\n")
}

/// Prompt for the external AI provider (written to its stdin).
pub fn ai_prompt(kind: AiKind, info: &BlockInfo, output: &str) -> String {
    let mut s = String::new();
    match kind {
        AiKind::Explain => s.push_str("EXPLAIN\n"),
        AiKind::Fix => s.push_str("FIX\n"),
    }
    let cmd = info.cmd.trim_end();
    s.push_str(&format!("Command: {cmd}\n"));
    let exit = match info.exit_code {
        Some(c) => c.to_string(),
        None => "running".to_string(),
    };
    s.push_str(&format!("Exit code: {exit}\n"));
    let cwd = info.cwd.as_deref().filter(|c| !c.is_empty()).unwrap_or("(unknown)");
    s.push_str(&format!("Cwd: {cwd}\n"));
    s.push_str(&format!("Output (last {AI_OUTPUT_LINES} lines):\n"));
    let tail = last_lines(output, AI_OUTPUT_LINES);
    s.push_str(&tail);
    if !tail.is_empty() && !tail.ends_with('\n') {
        s.push('\n');
    }
    match kind {
        AiKind::Explain => s.push_str("Explain this command and its output concisely.\n"),
        AiKind::Fix => {
            s.push_str("Return ONLY one corrected shell command, or nothing if nothing needs correcting.\n")
        }
    }
    s
}

/// `TADD_AI_CMD` from the environment, trimmed; `None` when unset or empty.
pub fn provider_cmd() -> Option<String> {
    std::env::var("TADD_AI_CMD")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

/// Run one AI provider command (`sh -c CMD`, prompt on stdin, answer on stdout)
/// with a timeout. Blocking — call from a background thread. Never panics.
pub fn run_ai(cmd: &str, prompt: &str, timeout: Duration) -> Result<String, String> {
    let mut child = Command::new("sh")
        .arg("-c")
        .arg(cmd)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("cannot start AI provider: {e}"))?;

    let mut stdin = child.stdin.take().ok_or_else(|| "AI provider stdin unavailable".to_string())?;
    let prompt_bytes = prompt.as_bytes().to_vec();
    let writer = thread::spawn(move || {
        let _ = stdin.write_all(&prompt_bytes);
        let _ = stdin.flush();
        // Dropping stdin closes the pipe so providers like `cat` finish.
    });
    let mut stdout = child.stdout.take().ok_or_else(|| "AI provider stdout unavailable".to_string())?;
    let mut stderr = child.stderr.take().ok_or_else(|| "AI provider stderr unavailable".to_string())?;
    let r_out = thread::spawn(move || {
        let mut v = Vec::new();
        let _ = stdout.read_to_end(&mut v);
        v
    });
    let r_err = thread::spawn(move || {
        let mut v = Vec::new();
        let _ = stderr.read_to_end(&mut v);
        v
    });

    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break st,
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    // Do not join the pipe threads: a grandchild may still hold
                    // stdout/stderr open; detach them so the timeout is prompt.
                    drop(writer);
                    drop(r_out);
                    drop(r_err);
                    return Err(format!(
                        "AI provider timed out after {}s",
                        timeout.as_secs().max(1)
                    ));
                }
                thread::sleep(Duration::from_millis(15));
            }
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("AI provider wait failed: {e}"));
            }
        }
    };
    let _ = writer.join();
    let out = r_out.join().unwrap_or_default();
    let err = r_err.join().unwrap_or_default();
    let so = String::from_utf8_lossy(&out).to_string();
    if !status.success() {
        let code = status
            .code()
            .map(|c| c.to_string())
            .unwrap_or_else(|| "signal".to_string());
        let se = String::from_utf8_lossy(&err);
        let last = se.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("");
        return Err(if last.trim().is_empty() {
            format!("AI provider exited {code}")
        } else {
            format!("AI provider exited {code}: {}", last.trim())
        });
    }
    if so.trim().is_empty() {
        return Err("AI provider returned empty output".to_string());
    }
    Ok(so)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn block(id: &str, pane: u32, cmd: &str) -> BlockInfo {
        BlockInfo {
            id: id.into(),
            pane,
            cmd: cmd.into(),
            cwd: Some("/tmp".into()),
            exit_code: Some(0),
            started_ms: 1000,
            ended_ms: Some(1012),
            duration_ms: Some(12),
            running: false,
            output_lines: 1,
        }
    }

    fn detail(id: &str, cmd: &str, exit: i32, output: &str) -> BlockDetail {
        let mut info = block(id, 0, cmd);
        info.exit_code = Some(exit);
        BlockDetail { info, output: output.into() }
    }

    // ---- row formatting

    #[test]
    fn duration_formatting() {
        assert_eq!(format_duration(0), "0ms");
        assert_eq!(format_duration(12), "12ms");
        assert_eq!(format_duration(999), "999ms");
        assert_eq!(format_duration(1000), "1.0s");
        assert_eq!(format_duration(1540), "1.5s");
        assert_eq!(format_duration(65_000), "1m05s");
    }

    #[test]
    fn block_row_finished_running_and_truncated() {
        let b = block("p0-b7", 0, "echo HELLO-S3");
        assert_eq!(format_block_row(&b, 80), "[0] p0-b7 0·12ms echo HELLO-S3");
        let mut run = b.clone();
        run.running = true;
        run.exit_code = None;
        run.duration_ms = None;
        assert_eq!(format_block_row(&run, 80), "[0] p0-b7 … echo HELLO-S3");
        assert!(format_block_row(&run, 80).contains("…"));
        // Long command truncated with ellipsis to max_chars total.
        let long = block("p1-b9", 1, &"x".repeat(100));
        let s = format_block_row(&long, 30);
        assert_eq!(s.chars().count(), 30);
        assert!(s.ends_with('…'));
        assert!(s.starts_with("[1] p1-b9 0·12ms "));
        // Empty cmd is labelled, newlines flattened.
        let mut empty = block("p0-b0", 0, "  ");
        assert!(format_block_row(&empty, 60).contains("(empty)"));
        empty.cmd = "echo a\necho b".into();
        let flat = format_block_row(&empty, 60);
        assert!(flat.contains("echo a echo b"), "{flat}");
        assert!(!flat.contains('\n'));
    }

    // ---- blocks overlay state

    fn overlay(n: usize) -> BlocksOverlay {
        let blocks = (0..n)
            .map(|i| block(&format!("p0-b{i}"), 0, &format!("cmd-{i}")))
            .collect::<Vec<_>>();
        BlocksOverlay::from_result(BlocksResult { blocks, total: n + 5 })
    }

    #[test]
    fn blocks_overlay_selection_and_visible_window() {
        let mut o = overlay(30);
        assert_eq!(o.len(), 30);
        assert_eq!(o.selected_block().unwrap().id, "p0-b0");
        assert_eq!(o.visible_range(), (0, 14));
        assert_eq!(o.footer(), "blocks 30 / total 35");
        o.move_selection(1);
        assert_eq!(o.selected, 1);
        o.move_selection(-1);
        o.move_selection(-1);
        assert_eq!(o.selected, 0);
        for _ in 0..15 {
            o.move_selection(1);
        }
        assert_eq!(o.selected, 15);
        assert_eq!(o.visible_range(), (2, 16));
        o.move_selection(999);
        assert_eq!(o.selected, 29);
        assert_eq!(o.visible_range(), (16, 30));
        assert_eq!(o.selected_block().unwrap().id, "p0-b29");
        o.to_top();
        assert_eq!((o.selected, o.list_offset), (0, 0));
        o.to_bottom();
        assert_eq!((o.selected, o.list_offset), (29, 16));
    }

    #[test]
    fn blocks_overlay_default_selection_skips_empty_prompt_block() {
        let mut blocks = vec![block("p0-b3", 0, ""), block("p0-b2", 0, "echo done")];
        blocks[0].running = true;
        let o = BlocksOverlay::from_result(BlocksResult { blocks, total: 2 });
        assert_eq!(o.selected, 1);
        assert_eq!(o.selected_block().unwrap().cmd, "echo done");
        assert_eq!(o.list_offset, 0);
        // All-empty list falls back to index 0.
        let e = BlocksOverlay::from_result(BlocksResult {
            blocks: vec![block("p0-b0", 0, "")],
            total: 1,
        });
        assert_eq!(e.selected, 0);
        // Selection far down keeps itself visible.
        let many: Vec<BlockInfo> = (0..30)
            .map(|i| block(&format!("p0-b{i}"), 0, if i == 16 { "target" } else { "" }))
            .collect();
        let o2 = BlocksOverlay::from_result(BlocksResult { blocks: many, total: 30 });
        assert_eq!(o2.selected, 16);
        assert_eq!(o2.visible_range(), (3, 17));
    }

    #[test]
    fn blocks_overlay_empty_error_and_loading() {
        let mut o = BlocksOverlay::with_error("blocks.list: no such session");
        assert_eq!(o.error.as_deref(), Some("blocks.list: no such session"));
        assert!(o.is_empty());
        assert_eq!(o.visible_range(), (0, 0));
        assert_eq!(o.footer(), "blocks 0 / total 0");
        o.move_selection(3);
        assert_eq!(o.selected, 0);
        o.clear_error();
        assert!(o.error.is_none());
        let o2 = overlay(3);
        assert_eq!(o2.selected, 0);
    }

    #[test]
    fn blocks_overlay_filter_by_cmd_and_id_substring() {
        let blocks = vec![
            block("p0-b1", 0, "echo alpha"),
            block("p0-b2", 0, "git status"),
            block("p1-b3", 1, "cargo test"),
            block("p0-b4", 0, "echo ALPHA-BETA"),
        ];
        let mut o = BlocksOverlay::from_result(BlocksResult { blocks, total: 4 });
        assert_eq!(o.len(), 4);
        // Case-insensitive substring over cmd, live while typing.
        o.start_filter();
        assert!(o.filter_input);
        for ch in "alpha".chars() {
            o.filter_typed(ch);
        }
        assert_eq!(o.filter, "alpha");
        assert_eq!(o.len(), 2);
        let ids: Vec<&str> = o.blocks.iter().map(|b| b.id.as_str()).collect();
        assert_eq!(ids, vec!["p0-b1", "p0-b4"]);
        assert_eq!(o.selected_block().unwrap().id, "p0-b1");
        assert!(o.footer().contains("blocks 2 / total 4"), "{}", o.footer());
        assert!(o.footer().contains("filter \"alpha\""), "{}", o.footer());
        // Backspace re-filters; filter by id substring.
        o.filter_backspace();
        assert_eq!(o.filter, "alph");
        assert_eq!(o.len(), 2);
        o.set_filter("p1-b3");
        assert_eq!(o.len(), 1);
        assert_eq!(o.selected_block().unwrap().id, "p1-b3");
        // No match -> empty list, selection/offset reset, overlay still open.
        o.set_filter("no-such-cmd");
        assert_eq!(o.len(), 0);
        assert_eq!((o.selected, o.list_offset), (0, 0));
        assert_eq!(o.visible_range(), (0, 0));
        assert!(o.filter_input, "filter mode is independent of matches");
        // Esc in filter clears it (overlay stays open, full list restored).
        o.clear_filter();
        assert_eq!(o.filter, "");
        assert!(!o.filter_input);
        assert_eq!(o.len(), 4);
        assert_eq!(o.footer(), "blocks 4 / total 4");
        // Control chars are ignored; plain typing starts a filter too.
        o.filter_typed('\n');
        assert_eq!(o.filter, "");
        o.start_filter();
        for ch in "cargo".chars() {
            o.filter_typed(ch);
        }
        assert_eq!(o.len(), 1);
        assert_eq!(o.selected_block().unwrap().id, "p1-b3");
    }

    // ---- block card

    #[test]
    fn card_header_and_scrolling() {
        let mut d = detail("p0-b7", "echo HELLO-S3", 0, &(0..50).map(|i| format!("L{i}")).collect::<Vec<_>>().join("\n"));
        d.info.duration_ms = Some(12);
        let mut card = BlockCard::new(d);
        assert_eq!(card.header(), "#p0-b7  echo HELLO-S3  exit=0  12ms  /tmp");
        assert_eq!(card.hint(), CARD_HINT);
        assert!(CARD_HINT.contains("r rerun"));
        assert!(CARD_HINT.contains("e explain"));
        assert!(CARD_HINT.contains("f fix"));
        assert!(CARD_HINT.contains("Esc back"));
        assert_eq!(card.total(), 50);
        assert_eq!(card.offset, 0);
        assert_eq!(card.visible().len(), CARD_VISIBLE_LINES);
        assert_eq!(card.visible()[0], "L0");
        card.scroll(3);
        assert_eq!(card.offset, 3);
        assert_eq!(card.top_line(), 4);
        card.page(1);
        assert_eq!(card.offset, 3 + CARD_VISIBLE_LINES - 1);
        card.scroll(9999);
        assert_eq!(card.offset, card.max_offset());
        assert_eq!(card.offset, 50 - CARD_VISIBLE_LINES);
        card.to_top();
        assert_eq!(card.offset, 0);
        card.page(-1);
        assert_eq!(card.offset, 0);
        card.to_bottom();
        assert_eq!(card.visible().last().unwrap(), "L49");
    }

    #[test]
    fn card_running_header_short_output_and_empty() {
        let mut d = detail("p0-b1", "", 0, "");
        d.info.running = true;
        d.info.exit_code = None;
        d.info.duration_ms = None;
        d.info.cwd = None;
        d.info.cmd = "".into();
        let card = BlockCard::new(d.clone());
        assert_eq!(card.header(), "#p0-b1  (empty)  exit=…  …  -");
        assert!(!card.hint().is_empty());
        assert_eq!(card.total(), 0);
        assert_eq!(card.max_offset(), 0);
        assert!(card.visible().is_empty());
        // Few lines than the window: no scrolling past 0.
        let d2 = detail("p0-b2", "false", 1, "oops");
        let mut c2 = BlockCard::new(d2);
        assert_eq!(c2.total(), 1);
        assert_eq!(c2.visible(), &["oops".to_string()]);
        c2.scroll(5);
        assert_eq!(c2.offset, 0);
        assert!(c2.header().contains("exit=1"));
    }

    // ---- prompts and helpers

    #[test]
    fn last_lines_and_first_nonempty() {
        let text = (0..100).map(|i| format!("L{i}")).collect::<Vec<_>>().join("\n");
        let tail = last_lines(&text, 60);
        assert_eq!(tail.lines().count(), 60);
        assert!(tail.starts_with("L40\n"));
        assert!(tail.ends_with("L99"));
        assert_eq!(last_lines("a\nb", 5), "a\nb");
        assert_eq!(last_lines("", 5), "");
        assert_eq!(first_nonempty_line("\n  \n  echo AIFIX-42  \nsecond\n"), Some("echo AIFIX-42"));
        assert_eq!(first_nonempty_line("   \n\t\n"), None);
        assert_eq!(first_nonempty_line(""), None);
    }

    #[test]
    fn ai_prompts_carry_context_and_keywords() {
        let mut info = block("p0-b7", 0, "echo HELLO-S3");
        info.exit_code = Some(1);
        info.cwd = Some("/work".into());
        let output = (0..80).map(|i| format!("out-{i}")).collect::<Vec<_>>().join("\n");

        let ex = ai_prompt(AiKind::Explain, &info, &output);
        assert!(ex.starts_with("EXPLAIN\n"));
        assert!(ex.contains("Command: echo HELLO-S3"), "{ex}");
        assert!(ex.contains("Exit code: 1"));
        assert!(ex.contains("Cwd: /work"));
        assert!(ex.contains("Output (last 60 lines):"));
        assert!(ex.contains("out-79"));
        assert!(ex.contains("out-20"));
        assert!(!ex.contains("out-19"), "only the last 60 lines");
        // Explain prompt must not trip the fake provider's FIX keyword check.
        assert!(!ex.to_ascii_lowercase().contains("fix"), "{ex}");

        let fx = ai_prompt(AiKind::Fix, &info, &output);
        assert!(fx.starts_with("FIX\n"));
        assert!(fx.contains("Command: echo HELLO-S3"));
        assert!(fx.contains("ONLY one corrected shell command"));
    }

    #[test]
    fn ai_prompt_defaults_when_fields_missing() {
        let info = BlockInfo { id: "p0-b0".into(), pane: 0, running: true, ..Default::default() };
        let p = ai_prompt(AiKind::Explain, &info, "");
        assert!(p.contains("Exit code: running"));
        assert!(p.contains("Cwd: (unknown)"));
        assert!(p.contains("Command: \n"));
    }

    // ---- AI overlay state

    #[test]
    fn ai_overlay_states_and_fix_command() {
        let b = block("p0-b7", 2, "echo HELLO-S3");
        let mut o = AiOverlay::new(1, AiKind::Fix, b.clone());
        assert_eq!(o.state, AiState::Thinking);
        assert_eq!(o.fix_command(), None);
        assert_eq!(o.hint(), "thinking…  ·  Esc cancel");
        assert!(o.title().starts_with("FIX p0-b7"));
        assert!(o.title().contains("echo HELLO-S3"));
        o.state = AiState::Done { text: "\n  echo AIFIX-42  \nsecond\n".into() };
        assert_eq!(o.fix_command().as_deref(), Some("echo AIFIX-42"));
        assert!(o.hint().contains("Enter run"));
        // Long answers scroll within AI_VISIBLE_LINES.
        o.state = AiState::Done { text: (0..40).map(|i| format!("line {i}")).collect::<Vec<_>>().join("\n") };
        assert_eq!(o.lines().len(), 40);
        assert_eq!(o.max_offset(), 40 - AI_VISIBLE_LINES);
        assert_eq!(o.visible_range(), (0, AI_VISIBLE_LINES));
        o.scroll(5);
        assert_eq!(o.visible_range(), (5, 5 + AI_VISIBLE_LINES));
        o.page(1);
        assert_eq!(o.offset, 5 + AI_VISIBLE_LINES - 1);
        o.scroll(999);
        assert_eq!(o.offset, o.max_offset());
        o.to_top();
        assert_eq!(o.offset, 0);
        o.to_bottom();
        assert_eq!(o.visible_range(), (40 - AI_VISIBLE_LINES, 40));
        // Explain never yields a runnable fix command.
        let mut e = AiOverlay::new(2, AiKind::Explain, b);
        e.state = AiState::Done { text: "AI-EXPLAINED: echo HELLO-S3".into() };
        assert_eq!(e.fix_command(), None);
        assert!(e.hint().contains("Esc back"));
        e.state = AiState::Error { message: "boom".into() };
        assert_eq!(e.hint(), "Esc back");
        assert!(e.lines().is_empty());
        assert_eq!(e.max_offset(), 0);
    }

    #[test]
    fn ai_overlay_no_provider_hint() {
        let b = block("p0-b7", 0, "echo HELLO-S3");
        let o = AiOverlay::no_provider(3, AiKind::Explain, b);
        assert!(matches!(o.state, AiState::NoProvider { .. }));
        let text = o.lines().join("\n");
        assert!(text.contains("TADD_AI_CMD"), "{text}");
        assert!(text.contains("scripts/fake_ai.sh"), "{text}");
        assert_eq!(o.fix_command(), None);
        assert_eq!(o.hint(), "Esc back");
        assert_eq!(o.max_offset(), 0);
    }

    // ---- provider runner

    #[test]
    fn run_ai_success_passes_prompt_on_stdin() {
        let out = run_ai("cat", "EXPLAIN\nCommand: echo HELLO-S3\n", Duration::from_secs(5)).unwrap();
        assert_eq!(out, "EXPLAIN\nCommand: echo HELLO-S3\n");
        let out2 = run_ai("printf 'echo AIFIX-42\\n'", "whatever", Duration::from_secs(5)).unwrap();
        assert_eq!(out2, "echo AIFIX-42\n");
    }

    #[test]
    fn run_ai_nonzero_exit_and_empty_output_are_errors() {
        let e = run_ai("echo boom >&2; exit 3", "p", Duration::from_secs(5)).unwrap_err();
        assert!(e.contains("exited 3"), "{e}");
        assert!(e.contains("boom"), "{e}");
        let e2 = run_ai("exit 7", "p", Duration::from_secs(5)).unwrap_err();
        assert_eq!(e2, "AI provider exited 7");
        let e3 = run_ai("printf '   \\n'", "p", Duration::from_secs(5)).unwrap_err();
        assert!(e3.contains("empty output"), "{e3}");
    }

    #[test]
    fn run_ai_timeout_kills_and_reports() {
        let t0 = Instant::now();
        let e = run_ai("sleep 5", "p", Duration::from_millis(150)).unwrap_err();
        assert!(e.contains("timed out"), "{e}");
        assert!(t0.elapsed() < Duration::from_secs(3), "timeout must not wait for sleep");
    }

    #[test]
    fn run_ai_real_fake_provider_script() {
        // scripts/fake_ai.sh lives at the repo root (crates/tadterm/../../scripts).
        let script = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../scripts/fake_ai.sh");
        if !script.exists() {
            eprintln!("skip: {} missing", script.display());
            return;
        }
        let cmd = format!("{}", script.display());
        let info = block("p0-b7", 0, "echo HELLO-S3");
        // Explain: no FIX keyword in the prompt.
        let ex = run_ai(&cmd, &ai_prompt(AiKind::Explain, &info, "HELLO-S3"), Duration::from_secs(5)).unwrap();
        assert!(ex.trim().starts_with("AI-EXPLAINED:"), "{ex}");
        assert!(ex.contains("echo HELLO-S3"), "{ex}");
        // Fix: keyword FIX.
        let fx = run_ai(&cmd, &ai_prompt(AiKind::Fix, &info, "HELLO-S3"), Duration::from_secs(5)).unwrap();
        assert_eq!(fx.trim(), "echo AIFIX-42");
    }
}
