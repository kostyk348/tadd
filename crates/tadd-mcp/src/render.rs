//! Plain-text rendering of daemon wire values.
//!
//! Everything here works on `serde_json::Value` so the crate stays free of a
//! `tadd-proto` dependency; unknown/missing fields degrade to placeholders
//! instead of failing.

use serde_json::Value;

/// Attribute bit marking the continuation cell of a wide character
/// (mirrors `tadd_vt::attrs::WIDE_CONT`).
pub const WIDE_CONT: u64 = 1 << 9;

fn scalar(v: &Value) -> String {
    match v {
        Value::Null => "none".to_string(),
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

fn field(v: &Value, key: &str) -> String {
    match v.get(key) {
        None | Some(Value::Null) => "none".to_string(),
        Some(x) => scalar(x),
    }
}

fn field_or(v: &Value, key: &str, default: &str) -> String {
    match v.get(key) {
        None | Some(Value::Null) => default.to_string(),
        Some(x) => scalar(x),
    }
}

/// Reconstruct plain text of the visible screen from a wire `Frame`
/// (trailing blanks trimmed per line, wide-character continuation cells
/// skipped).
pub fn frame_text(frame: &Value) -> String {
    let cols = frame.get("cols").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
    let rows = frame.get("rows").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
    let empty: Vec<Value> = Vec::new();
    let cells = frame
        .get("cells")
        .and_then(|v| v.as_array())
        .unwrap_or(&empty);
    if cols == 0 || rows == 0 {
        return String::new();
    }
    let mut lines: Vec<String> = Vec::with_capacity(rows);
    for r in 0..rows {
        let mut line = String::new();
        for c in 0..cols {
            if let Some(cell) = cells.get(r * cols + c) {
                let attrs = cell.get("a").and_then(|v| v.as_u64()).unwrap_or(0);
                if attrs & WIDE_CONT != 0 {
                    continue;
                }
                if let Some(ch) = cell.get("ch").and_then(|v| v.as_str()) {
                    line.push_str(ch);
                }
            }
        }
        let trimmed = line.trim_end();
        lines.push(trimmed.to_string());
    }
    lines.join("\n")
}

/// Text of a `Snapshot`: `scrollback_text` when scrollback was requested and
/// present, otherwise the visible frame.
pub fn snapshot_text(data: &Value, scrollback: bool) -> String {
    if scrollback {
        if let Some(t) = data.get("scrollback_text").and_then(|v| v.as_str()) {
            if !t.is_empty() {
                return t.to_string();
            }
        }
    }
    match data.get("frame") {
        Some(f) if f.is_object() => frame_text(f),
        _ => data.to_string(),
    }
}

/// OSC 8 hyperlink section appended to a `tadd_snapshot` result when `links`
/// is requested: one `row R col C len L uri` line per span, or `(no links)`.
pub fn links_section(data: &Value) -> String {
    let links = data
        .get("frame")
        .and_then(|f| f.get("links"))
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    let mut out = String::from("--- links ---");
    if links.is_empty() {
        out.push_str("\n(no links)");
        return out;
    }
    for l in &links {
        out.push_str(&format!(
            "\nrow {} col {} len {} {}",
            field(l, "row"),
            field(l, "col"),
            field(l, "len"),
            field_or(l, "uri", "")
        ));
    }
    out
}

/// Short human summary of a `World` (session, panes, focus, broadcast, camera).
pub fn world_summary(world: &Value) -> String {
    let session = field_or(world, "session", "?");
    let panes = world
        .get("panes")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    let focus = field(world, "focus");
    let broadcast: Vec<String> = world
        .get("broadcast")
        .and_then(|v| v.as_array())
        .map(|a| a.iter().map(scalar).collect())
        .unwrap_or_default();
    let mut out = format!(
        "session: {session}\npanes: {}\nfocus: {focus}\nbroadcast: [{}]",
        panes.len(),
        broadcast.join(", ")
    );
    if let Some(cam) = world.get("camera").filter(|c| c.is_object()) {
        out.push_str(&format!(
            "\ncamera: x={} y={} zoom={}",
            field(cam, "x"),
            field(cam, "y"),
            field(cam, "zoom")
        ));
    }
    for p in &panes {
        out.push_str(&format!(
            "\n  pane {}: x={} y={} {}x{} alive={} shell={} title={}",
            field(p, "id"),
            field(p, "x"),
            field(p, "y"),
            field_or(p, "cols", "?"),
            field_or(p, "rows", "?"),
            field_or(p, "alive", "?"),
            field_or(p, "shell", ""),
            field_or(p, "title", "")
        ));
    }
    out
}

fn clean(s: &str) -> String {
    let mapped: String = s
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    if mapped.chars().count() > 60 {
        mapped.chars().take(60).collect()
    } else {
        mapped
    }
}

/// Text table of `session.list` output.
pub fn sessions_table(data: &Value) -> String {
    let sessions = match data.get("sessions").and_then(|v| v.as_array()) {
        Some(s) => s,
        None => return data.to_string(),
    };
    if sessions.is_empty() {
        return "no sessions".to_string();
    }
    let rows: Vec<Vec<String>> = sessions
        .iter()
        .map(|s| {
            let cols = s.get("cols").and_then(|v| v.as_u64()).unwrap_or(0);
            let rows_n = s.get("rows").and_then(|v| v.as_u64()).unwrap_or(0);
            let alive = s.get("alive").and_then(|v| v.as_bool()).unwrap_or(false);
            let pid = s.get("pid").and_then(|v| v.as_i64()).unwrap_or(0);
            let panes = s.get("panes").and_then(|v| v.as_u64()).unwrap_or(0);
            let shell = clean(s.get("shell").and_then(|v| v.as_str()).unwrap_or(""));
            let title = clean(s.get("title").and_then(|v| v.as_str()).unwrap_or(""));
            vec![
                clean(s.get("name").and_then(|v| v.as_str()).unwrap_or("")),
                format!("{cols}x{rows_n}"),
                alive.to_string(),
                pid.to_string(),
                panes.to_string(),
                shell,
                title,
            ]
        })
        .collect();
    let headers: Vec<String> = ["NAME", "SIZE", "ALIVE", "PID", "PANES", "SHELL", "TITLE"]
        .iter()
        .map(|h| h.to_string())
        .collect();
    let mut widths: Vec<usize> = headers.iter().map(|h| h.chars().count()).collect();
    for r in &rows {
        for (i, cell) in r.iter().enumerate() {
            widths[i] = widths[i].max(cell.chars().count());
        }
    }
    let mut all: Vec<Vec<String>> = vec![headers];
    all.extend(rows);
    let mut out = String::new();
    for (ri, row) in all.iter().enumerate() {
        for (i, cell) in row.iter().enumerate() {
            if i > 0 {
                out.push_str("  ");
            }
            out.push_str(cell);
            if i + 1 < row.len() {
                let pad = widths[i].saturating_sub(cell.chars().count());
                for _ in 0..pad {
                    out.push(' ');
                }
            }
        }
        if ri + 1 < all.len() {
            out.push('\n');
        }
    }
    out
}

/// Text for `pane.new` / `split` / `pane.undelete` results:
/// `pane <id> x=<x> y=<y> cols=<cols> rows=<rows>`.
pub fn pane_result_text(data: &Value) -> String {
    let pane_value = data.get("pane").cloned().unwrap_or(Value::Null);
    let pane_id = pane_value.as_u64();
    let mut geom: Option<Value> = None;
    if let Some(panes) = data
        .get("world")
        .and_then(|w| w.get("panes"))
        .and_then(|v| v.as_array())
    {
        for p in panes {
            if p.get("id").and_then(|v| v.as_u64()) == pane_id {
                geom = Some(p.clone());
                break;
            }
        }
    }
    match geom {
        Some(p) => format!(
            "pane {} x={} y={} cols={} rows={}",
            field(&p, "id"),
            field(&p, "x"),
            field(&p, "y"),
            field(&p, "cols"),
            field(&p, "rows")
        ),
        None => format!("pane {}", scalar(&pane_value)),
    }
}

/// Text for `search` results: one line per match plus the totals line.
pub fn search_text(data: &Value) -> String {
    let matches = data
        .get("matches")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    let total = data
        .get("total")
        .and_then(|v| v.as_u64())
        .unwrap_or(matches.len() as u64);
    let mut out = String::new();
    for m in &matches {
        let sb = if m.get("scrollback").and_then(|v| v.as_bool()).unwrap_or(false) {
            " [SB]"
        } else {
            ""
        };
        out.push_str(&format!(
            "pane {} line {}{} {}\n",
            field(m, "pane"),
            field(m, "line"),
            sb,
            field_or(m, "text", "")
        ));
    }
    out.push_str(&format!("matches: {} (total {total})", matches.len()));
    out
}

/// `broadcast: [1, 2]` or `broadcast: off`.
pub fn broadcast_line(panes: &[u32]) -> String {
    if panes.is_empty() {
        "broadcast: off".to_string()
    } else {
        let list: Vec<String> = panes.iter().map(|p| p.to_string()).collect();
        format!("broadcast: [{}]", list.join(", "))
    }
}

/// Like `field`, but renders missing/null as `-` (for block cards).
fn field_dash(v: &Value, key: &str) -> String {
    match v.get(key) {
        None | Some(Value::Null) => "-".to_string(),
        Some(x) => scalar(x),
    }
}

/// Text for `blocks.list`: one line per block plus the totals line.
pub fn blocks_text(data: &Value) -> String {
    let blocks = data
        .get("blocks")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    let total = data
        .get("total")
        .and_then(|v| v.as_u64())
        .unwrap_or(blocks.len() as u64);
    let mut out = String::new();
    for b in &blocks {
        let exit = field_dash(b, "exit_code");
        let dur = match b.get("duration_ms").and_then(|v| v.as_u64()) {
            Some(d) => format!("{d}ms"),
            None => "-".to_string(),
        };
        let cmd = clean(b.get("cmd").and_then(|v| v.as_str()).unwrap_or(""));
        out.push_str(&format!(
            "{}  pane {}  exit {}  {}  {}\n",
            field_or(b, "id", "?"),
            field(b, "pane"),
            exit,
            dur,
            cmd
        ));
    }
    out.push_str(&format!("blocks: {} (total {total})", blocks.len()));
    out
}

/// Text card for `block.get`: one field per line then the captured output.
pub fn block_text(data: &Value) -> String {
    let mut out = String::new();
    out.push_str(&format!("id: {}\n", field_or(data, "id", "?")));
    out.push_str(&format!("pane: {}\n", field_dash(data, "pane")));
    out.push_str(&format!(
        "cmd: {}\n",
        field_or(data, "cmd", "")
    ));
    out.push_str(&format!("cwd: {}\n", field_dash(data, "cwd")));
    out.push_str(&format!("exit: {}\n", field_dash(data, "exit_code")));
    out.push_str(&format!(
        "started_ms: {}\n",
        field_dash(data, "started_ms")
    ));
    out.push_str(&format!("ended_ms: {}\n", field_dash(data, "ended_ms")));
    out.push_str(&format!(
        "duration_ms: {}\n",
        field_dash(data, "duration_ms")
    ));
    out.push_str(&format!(
        "running: {}\n",
        field_or(data, "running", "false")
    ));
    out.push_str(&format!(
        "output_lines: {}\n",
        field_dash(data, "output_lines")
    ));
    out.push_str("--- output ---\n");
    if let Some(o) = data.get("output").and_then(|v| v.as_str()) {
        out.push_str(o);
        if !o.is_empty() && !o.ends_with('\n') {
            out.push('\n');
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn frame_from(lines: &[&str], cols: usize, rows: usize) -> Value {
        let mut cells = Vec::new();
        for r in 0..rows {
            let chars: Vec<char> = lines.get(r).copied().unwrap_or("").chars().collect();
            for c in 0..cols {
                let ch = chars.get(c).copied().unwrap_or(' ');
                cells.push(json!({"ch": ch.to_string(), "fg": 0, "bg": 0, "a": 0}));
            }
        }
        json!({"cols": cols, "rows": rows, "cells": cells})
    }

    #[test]
    fn frame_text_trims_trailing_blanks() {
        let f = frame_from(&["$ echo hi", "hi", "$"], 20, 3);
        assert_eq!(frame_text(&f), "$ echo hi\nhi\n$");
    }

    #[test]
    fn frame_text_skips_wide_cont_cells() {
        let mut cells = Vec::new();
        // cols=4 rows=1: 'Ж' + continuation + 'x' + ' '
        cells.push(json!({"ch": "Ж", "fg": 0, "bg": 0, "a": 1 << 8}));
        cells.push(json!({"ch": "Ж", "fg": 0, "bg": 0, "a": WIDE_CONT}));
        cells.push(json!({"ch": "x", "fg": 0, "bg": 0, "a": 0}));
        cells.push(json!({"ch": " ", "fg": 0, "bg": 0, "a": 0}));
        let f = json!({"cols": 4, "rows": 1, "cells": cells});
        assert_eq!(frame_text(&f), "Жx");
    }

    #[test]
    fn frame_text_survives_garbage() {
        assert_eq!(frame_text(&json!({})), "");
        assert_eq!(frame_text(&json!({"cols": 3, "rows": 1})), "");
        assert_eq!(frame_text(&json!({"cols": 2, "rows": 1, "cells": [{"ch": "a"}]})), "a");
    }

    #[test]
    fn snapshot_text_prefers_scrollback_when_requested() {
        let f = frame_from(&["screen"], 10, 1);
        let snap = json!({"frame": f, "scrollback_text": "old\nscreen"});
        assert_eq!(snapshot_text(&snap, true), "old\nscreen");
        assert_eq!(snapshot_text(&snap, false), "screen");
        let no_sb = json!({"frame": snap["frame"], "scrollback_text": ""});
        assert_eq!(snapshot_text(&no_sb, true), "screen");
    }

    #[test]
    fn links_section_lists_spans_or_none() {
        let f = frame_from(&["$ echo hi"], 20, 1);
        let empty = json!({"frame": f});
        assert_eq!(links_section(&empty), "--- links ---\n(no links)");
        let none_field = json!({"frame": {"cols": 20, "rows": 1, "cells": [], "links": []}});
        assert_eq!(links_section(&none_field), "--- links ---\n(no links)");
        let snap = json!({"frame": {
            "cols": 20, "rows": 1, "cells": [],
            "links": [
                {"row": 0, "col": 2, "len": 8, "uri": "https://a.test/x"},
                {"row": 1, "col": 0, "len": 3, "uri": "https://b.test/"}
            ]
        }});
        assert_eq!(
            links_section(&snap),
            "--- links ---\nrow 0 col 2 len 8 https://a.test/x\nrow 1 col 0 len 3 https://b.test/"
        );
        // No frame object at all: degrade to "(no links)" instead of failing.
        assert_eq!(links_section(&json!({})), "--- links ---\n(no links)");
    }

    #[test]
    fn world_summary_lists_panes() {
        let w = json!({
            "session": "main",
            "panes": [
                {"id": 0, "x": 0, "y": 0, "cols": 80, "rows": 24, "alive": true, "shell": "/bin/sh", "title": "sh"},
                {"id": 1, "x": 80, "y": 0, "cols": 80, "rows": 24, "alive": false, "shell": "/bin/fish", "title": "fish"}
            ],
            "focus": 1,
            "broadcast": [0, 1],
            "camera": {"x": 0.5, "y": 0.0, "zoom": 1.0}
        });
        let s = world_summary(&w);
        assert!(s.contains("session: main"));
        assert!(s.contains("panes: 2"));
        assert!(s.contains("focus: 1"));
        assert!(s.contains("broadcast: [0, 1]"));
        assert!(s.contains("pane 0: x=0 y=0 80x24 alive=true"));
        assert!(s.contains("pane 1: x=80 y=0 80x24 alive=false shell=/bin/fish title=fish"));
    }

    #[test]
    fn sessions_table_has_header_and_rows() {
        let d = json!({"sessions": [
            {"name": "main", "cols": 80, "rows": 24, "alive": true, "pid": 42, "shell": "/bin/sh", "title": "sh", "panes": 1},
            {"name": "work", "cols": 100, "rows": 30, "alive": false, "pid": 7, "shell": "/bin/fish", "title": "fish", "panes": 3}
        ]});
        let t = sessions_table(&d);
        let lines: Vec<&str> = t.lines().collect();
        assert_eq!(lines.len(), 3);
        assert!(lines[0].starts_with("NAME"));
        assert!(lines[1].contains("main") && lines[1].contains("80x24") && lines[1].contains("true"));
        assert!(lines[2].contains("work") && lines[2].contains("100x30") && lines[2].contains("fish"));
        assert_eq!(sessions_table(&json!({"sessions": []})), "no sessions");
    }

    #[test]
    fn pane_result_text_reads_geometry_from_world() {
        let d = json!({"pane": 1, "world": {"panes": [{"id": 0, "x": 0, "y": 0, "cols": 80, "rows": 24}, {"id": 1, "x": 80, "y": 0, "cols": 80, "rows": 24}]}});
        assert_eq!(pane_result_text(&d), "pane 1 x=80 y=0 cols=80 rows=24");
        assert_eq!(pane_result_text(&json!({"pane": 3})), "pane 3");
    }

    #[test]
    fn search_text_marks_scrollback_and_total() {
        let d = json!({"matches": [
            {"pane": 0, "line": 3, "text": "echo HELLO-42", "scrollback": true},
            {"pane": 1, "line": 5, "text": "HELLO-42", "scrollback": false}
        ], "total": 9});
        let t = search_text(&d);
        assert_eq!(
            t,
            "pane 0 line 3 [SB] echo HELLO-42\npane 1 line 5 HELLO-42\nmatches: 2 (total 9)"
        );
    }

    #[test]
    fn broadcast_line_formats_empty_and_list() {
        assert_eq!(broadcast_line(&[]), "broadcast: off");
        assert_eq!(broadcast_line(&[1, 3]), "broadcast: [1, 3]");
    }

    #[test]
    fn blocks_text_lists_newest_first_and_total() {
        let d = json!({
            "blocks": [
                {"id": "p0-b2", "pane": 0, "cmd": "echo HELLO-42", "cwd": "/tmp", "exit_code": 0, "started_ms": 1000, "ended_ms": 1012, "duration_ms": 12, "running": false, "output_lines": 2},
                {"id": "p1-b0", "pane": 1, "cmd": "false", "cwd": null, "exit_code": 1, "started_ms": 900, "ended_ms": 905, "duration_ms": 5, "running": false, "output_lines": 0},
                {"id": "p1-b1", "pane": 1, "cmd": "", "cwd": null, "exit_code": null, "started_ms": 950, "ended_ms": null, "duration_ms": null, "running": true, "output_lines": 0}
            ],
            "total": 7
        });
        let t = blocks_text(&d);
        let lines: Vec<&str> = t.lines().collect();
        assert_eq!(lines.len(), 4);
        assert_eq!(lines[0], "p0-b2  pane 0  exit 0  12ms  echo HELLO-42");
        assert_eq!(lines[1], "p1-b0  pane 1  exit 1  5ms  false");
        assert_eq!(lines[2], "p1-b1  pane 1  exit -  -  ");
        assert_eq!(lines[3], "blocks: 3 (total 7)");
        assert_eq!(blocks_text(&json!({"blocks": [], "total": 0})), "blocks: 0 (total 0)");
    }

    #[test]
    fn block_text_renders_card_and_output() {
        let d = json!({
            "id": "p0-b2", "pane": 0, "cmd": "echo HELLO-42", "cwd": "/tmp",
            "exit_code": 0, "started_ms": 1000, "ended_ms": 1012,
            "duration_ms": 12, "running": false, "output_lines": 2,
            "output": "HELLO-42\nsecond"
        });
        let t = block_text(&d);
        assert!(t.contains("id: p0-b2\n"));
        assert!(t.contains("pane: 0\n"));
        assert!(t.contains("cmd: echo HELLO-42\n"));
        assert!(t.contains("cwd: /tmp\n"));
        assert!(t.contains("exit: 0\n"));
        assert!(t.contains("duration_ms: 12\n"));
        assert!(t.contains("running: false\n"));
        assert!(t.contains("output_lines: 2\n"));
        assert!(t.ends_with("--- output ---\nHELLO-42\nsecond\n"));
        let empty = block_text(&json!({"id": "p0-b0", "pane": 0, "cmd": "", "running": true, "output": ""}));
        assert!(empty.contains("cwd: -\n"));
        assert!(empty.contains("exit: -\n"));
        assert!(empty.ends_with("--- output ---\n"));
    }
}
