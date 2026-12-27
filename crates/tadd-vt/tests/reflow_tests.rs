//! S6 reflow tests for `Screen::resize` (main screen joins soft-wrapped lines
//! and re-wraps them; alt screen keeps clip/pad behaviour).

use tadd_vt::attrs::*;
use tadd_vt::{Color, Screen};

fn feed(s: &mut Screen, txt: &str) {
    s.feed(txt.as_bytes());
}

fn row(s: &Screen, r: usize) -> String {
    s.row_text(r)
}

/// Concatenate the non-empty visible rows (and scrollback) so text loss can be
/// checked regardless of the current wrap points.
fn joined_all(s: &Screen) -> String {
    let mut out = String::new();
    for line in s.scrollback() {
        for cell in line {
            if cell.attrs & WIDE_CONT == 0 {
                out.push(cell.ch);
            }
        }
    }
    for r in 0..s.rows() {
        for c in 0..s.cols() {
            let cell = s.cell_at(r, c);
            if cell.attrs & WIDE_CONT == 0 {
                out.push(cell.ch);
            }
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join("")
}

#[test]
fn reflow_20_10_20_roundtrip_text_preserved() {
    let text = "the quick brown fox jumps over the lazy dog";
    let mut s = Screen::new(20, 6);
    feed(&mut s, text);
    assert_eq!(row(&s, 0), "the quick brown fox");
    assert_eq!(row(&s, 1), "jumps over the lazy");
    assert_eq!(row(&s, 2), "dog");
    assert!(!s.line_continuation()[0]);
    assert!(s.line_continuation()[1]);
    assert!(s.line_continuation()[2]);
    let before = s.text();
    let cur_before = s.cursor();
    assert_eq!(cur_before, (2, 3));

    // Narrow 20 -> 10.
    s.resize(10, 10);
    assert_eq!(
        s.text(),
        "the quick\nbrown fox\njumps over\n the lazy\ndog\n\n\n\n\n"
    );
    // Cursor stays after the last word "dog" on its new row.
    let (r, c) = s.cursor();
    assert_eq!(row(&s, r), "dog");
    assert_eq!(c, 3);
    assert_eq!(r, 4);

    // Widen 10 -> 20: the original wrapping comes back, nothing is lost.
    s.resize(20, 6);
    assert_eq!(s.text(), before);
    assert_eq!(s.cursor(), cur_before);
    assert!(s.text().contains("the quick brown fox"));
    assert!(s.text().contains("jumps over the lazy"));
    assert!(s.text().contains("dog"));
}

#[test]
fn reflow_cursor_on_last_word_and_typing_after_resize() {
    let mut s = Screen::new(20, 4);
    feed(&mut s, "echo the quick brown fox is here");
    // 32 chars in 20 cols: row0 20, row1 12 -> cursor at (1,12).
    assert_eq!(s.cursor(), (1, 12));
    s.resize(8, 6);
    assert_eq!(
        s.text(),
        "echo the\n quick b\nrown fox\n is here\n\n"
    );
    // 32 chars fill 4 rows of 8 exactly; cursor has wrap pending at row 3.
    assert_eq!(s.cursor(), (3, 7));
    // Typing continues right where the cursor was (wrap to the next row).
    feed(&mut s, "!");
    assert_eq!(row(&s, 3), " is here");
    assert_eq!(row(&s, 4), "!");
    assert_eq!(s.cursor(), (4, 1));

    // Growing back reassembles the sentence around the new text.
    s.resize(40, 4);
    assert_eq!(row(&s, 0), "echo the quick brown fox is here!");
    assert_eq!(s.cursor(), (0, 33));
}

#[test]
fn reflow_odd_and_even_widths_roundtrip() {
    let line = "abcdefghijklmnopqrstuvwxyz0123456789";
    for cols in [7usize, 4, 5, 6, 3, 8, 12] {
        let mut s = Screen::new(cols, 20);
        feed(&mut s, line);
        let before = s.text();
        // Shrink and grow through several widths; text must always survive.
        for target in [3usize, 5, 4, 8, 6, 7, cols] {
            s.resize(target, 20);
            let got: String = (0..s.rows()).map(|r| row(&s, r)).collect();
            assert_eq!(got, line, "text lost at cols {cols} -> {target}");
            assert!(s.cells().len() == s.cols() * s.rows());
        }
        s.resize(cols, 20);
        assert_eq!(s.text(), before, "roundtrip changed layout at cols={cols}");
    }
}

#[test]
fn reflow_wide_cjk_on_boundary_never_split() {
    let mut s = Screen::new(6, 3);
    // "ab" + 中 + 文 + "cd" = 8 columns: row0 = ab中文 (6 cols), row1 = cd.
    feed(&mut s, "ab中文cd");
    assert_eq!(row(&s, 0), "ab中文");
    assert_eq!(row(&s, 1), "cd");
    assert!(s.line_continuation()[1]);

    // Resize to 5: "ab中" fills 4 cols, 文 (width 2) does not fit -> pad a
    // space on row0 and move 文 whole to row1.
    s.resize(5, 5);
    assert_eq!(row(&s, 0), "ab中");
    assert_eq!(row(&s, 1), "文cd");
    // The pad cell is a plain space, the wide char starts at column 0.
    assert_eq!(s.cell_at(0, 4).ch, ' ');
    assert_eq!(s.cell_at(0, 4).attrs & (WIDE | WIDE_CONT), 0);
    let lead = s.cell_at(1, 0);
    assert_eq!(lead.ch, '文');
    assert_ne!(lead.attrs & WIDE, 0);
    assert_ne!(s.cell_at(1, 1).attrs & WIDE_CONT, 0);

    // No orphaned WIDE/WIDE_CONT anywhere.
    for r in 0..s.rows() {
        for c in 0..s.cols() {
            let a = s.cell_at(r, c).attrs;
            if a & WIDE != 0 {
                assert!(c + 1 < s.cols(), "wide lead at last column");
                assert_ne!(s.cell_at(r, c + 1).attrs & WIDE_CONT, 0);
            }
            if a & WIDE_CONT != 0 {
                assert!(c > 0, "orphan continuation at col 0");
                assert_ne!(s.cell_at(r, c - 1).attrs & WIDE, 0);
            }
        }
    }

    // Back to 6: "ab中文" / "cd".
    s.resize(6, 3);
    assert_eq!(row(&s, 0), "ab中文");
    assert_eq!(row(&s, 1), "cd");

    // Wide enough for everything: one row.
    s.resize(10, 2);
    assert_eq!(row(&s, 0), "ab中文cd");
    assert_eq!(s.cursor(), (0, 8));
}

#[test]
fn reflow_wide_cjk_odd_widths() {
    // 3 wide chars (6 cells) in a 5-col screen then 3 cols then 2 cols.
    for cols in [5usize, 3, 2, 4] {
        let mut s = Screen::new(cols, 10);
        feed(&mut s, "中文汉字中");
        let got: String = (0..s.rows())
            .map(|r| row(&s, r))
            .collect::<Vec<_>>()
            .join("");
        assert_eq!(got, "中文汉字中", "lost wide chars at cols={cols}");
        for r in 0..s.rows() {
            for c in 0..s.cols() {
                let a = s.cell_at(r, c).attrs;
                if a & WIDE != 0 {
                    assert!(c + 1 < s.cols());
                    assert_ne!(s.cell_at(r, c + 1).attrs & WIDE_CONT, 0);
                }
                if a & WIDE_CONT != 0 {
                    assert!(c > 0);
                    assert_ne!(s.cell_at(r, c - 1).attrs & WIDE, 0);
                }
            }
        }
        s.resize(10, 4);
        assert_eq!(row(&s, 0), "中文汉字中");
    }
}

#[test]
fn reflow_attrs_colors_and_links_travel_with_cells() {
    let mut s = Screen::new(10, 3);
    // 10 cells: A..G bold red + OSC 8 link, H..J underlined indexed fg.
    feed(
        &mut s,
        "\x1b]8;;https://example.org/reflow\x07\x1b[1;31mABCDEFG\x1b[7;44mHIJ\x1b[0m\x1b]8;;\x07",
    );
    assert_eq!(row(&s, 0), "ABCDEFGHIJ");

    s.resize(4, 5);
    assert_eq!(row(&s, 0), "ABCD");
    assert_eq!(row(&s, 1), "EFGH");
    assert_eq!(row(&s, 2), "IJ");
    assert!(s.line_continuation()[1]);
    assert!(s.line_continuation()[2]);
    assert!(!s.line_continuation()[3]);

    // Every original cell keeps its attributes/fg/bg/link.
    let check_a_g = |s: &Screen, ch: char, idx: usize| {
        let (r, c) = (idx / 4, idx % 4);
        let cell = s.cell_at(r, c);
        assert_eq!(cell.ch, ch, "char at {r},{c}");
        assert_ne!(cell.attrs & BOLD, 0);
        assert_eq!(cell.fg, Color::Indexed(1));
        assert_eq!(s.hyperlink_at(r, c), Some("https://example.org/reflow"));
    };
    for (i, ch) in "ABCDEFG".chars().enumerate() {
        check_a_g(&s, ch, i);
    }
    // H (index 7) lands at row1 col3, I at row2 col0, J at row2 col1.
    let h = s.cell_at(1, 3);
    assert_eq!(h.ch, 'H');
    assert_ne!(h.attrs & REVERSE, 0);
    assert_eq!(h.bg, Color::Indexed(4));
    assert_eq!(s.hyperlink_at(1, 3), Some("https://example.org/reflow"));
    let i = s.cell_at(2, 0);
    assert_eq!(i.ch, 'I');
    assert_eq!(s.hyperlink_at(2, 0), Some("https://example.org/reflow"));
    let j = s.cell_at(2, 1);
    assert_eq!(j.ch, 'J');
    assert_eq!(s.hyperlink_at(2, 1), Some("https://example.org/reflow"));

    // Back to 10 wide: single row, one 10-cell link span.
    s.resize(10, 3);
    assert_eq!(row(&s, 0), "ABCDEFGHIJ");
    let spans = s.hyperlink_spans();
    assert_eq!(spans.len(), 1, "{spans:?}");
    assert_eq!(spans[0].row, 0);
    assert_eq!(spans[0].col, 0);
    assert_eq!(spans[0].len, 10);
    assert_eq!(s.cell_at(0, 9).bg, Color::Indexed(4));
}

#[test]
fn reflow_alt_screen_keeps_clip_pad_no_reflow() {
    let mut s = Screen::new(6, 3);
    feed(&mut s, "hello");
    feed(&mut s, "\x1b[?1049h");
    assert!(s.alt_screen());
    feed(&mut s, "\x1b[2J\x1b[H");
    feed(&mut s, "ABCDEFGHI"); // row0 ABCDEF, row1 GHI (wrapped row, no flag used)
    assert_eq!(row(&s, 1), "GHI");
    // Narrowing the alt screen clips (no reflow into extra rows).
    s.resize(4, 3);
    assert!(!s.alt_screen());
    assert_eq!(s.text(), "ABCD\nGHI\n");

    // Widening the alt screen pads without reflow/merging.
    let mut s = Screen::new(6, 3);
    feed(&mut s, "\x1b[?1049h\x1b[2J\x1b[HABCDEFGHI");
    assert_eq!(row(&s, 1), "GHI");
    s.resize(10, 4);
    assert!(!s.alt_screen());
    assert_eq!(s.text(), "ABCDEF\nGHI\n\n");
}

#[test]
fn reflow_scrollback_flags_preserved() {
    // 6x2: a 4-row wrapped line pushes two rows into scrollback; the second
    // scrollback line is a continuation of the first.
    let mut s = Screen::new(6, 2);
    feed(&mut s, "AAAAAABBBBBBCCCCCCDDDDDD");
    assert_eq!(s.scrollback_len(), 2);
    assert_eq!(s.scrollback_continuation(), &[false, true]);
    let sb0: String = s.scrollback()[0].iter().map(|c| c.ch).collect();
    let sb1: String = s.scrollback()[1].iter().map(|c| c.ch).collect();
    assert_eq!(sb0, "AAAAAA");
    assert_eq!(sb1, "BBBBBB");
    assert!(s.line_continuation()[0]);
    assert!(s.line_continuation()[1]);

    // Full logical text survives a narrower reflow.
    let joined_before = joined_all(&s);
    s.resize(4, 6);
    assert_eq!(joined_all(&s), joined_before);
    assert_eq!(joined_before, "AAAAAABBBBBBCCCCCCDDDDDD");
    // Scrollback keeps the continuation relation: the first screen row still
    // continues the last scrollback line.
    let sb = s.scrollback();
    let sbc = s.scrollback_continuation();
    assert_eq!(sb.len(), sbc.len());
    if s.line_continuation()[0] {
        assert_eq!(*sbc.last().unwrap(), true);
    }
    // No line loss: scrollback + screen contains all 24 chars.
    let total_chars: usize = sb.iter().map(|l| l.len()).sum::<usize>()
        + s.cells().len();
    assert_eq!(total_chars, (sb.len() + s.rows()) * s.cols());
}

#[test]
fn reflow_shrink_rows_fills_scrollback_with_flags() {
    let mut s = Screen::new(10, 6);
    feed(&mut s, "a\r\nb\r\nc\r\nd\r\ne\r\nf");
    assert_eq!(s.scrollback_len(), 0);
    assert_eq!(s.cursor(), (5, 1));

    s.resize(10, 3);
    assert_eq!(s.scrollback_len(), 3);
    assert_eq!(s.scrollback_continuation(), &[false, false, false]);
    assert_eq!(s.text_with_scrollback(), "a\nb\nc\nd\ne\nf");
    assert_eq!(s.text(), "d\ne\nf");
    assert_eq!(s.cursor(), (2, 1));

    // Growing back brings the lines out of scrollback again.
    s.resize(10, 6);
    assert_eq!(s.scrollback_len(), 0);
    assert_eq!(s.text_with_scrollback(), "a\nb\nc\nd\ne\nf");
    assert_eq!(s.text(), "a\nb\nc\nd\ne\nf");
    assert_eq!(s.cursor(), (5, 1));
}

#[test]
fn reflow_shrink_rows_keeps_wrapped_line_flags_in_scrollback() {
    // 5 cols, 3 rows: wrapped line spanning more than the screen height.
    let mut s = Screen::new(5, 3);
    feed(&mut s, "abcdefghijklmno"); // 15 chars = 3 rows of 5
    assert_eq!(s.scrollback_len(), 0);
    assert_eq!(s.text(), "abcde\nfghij\nklmno");
    assert_eq!(s.line_continuation(), &[false, true, true]);

    // Shrink rows to 2: the top wrapped segment goes to scrollback with its
    // flag, and the rest keeps the continuation chain.
    s.resize(5, 2);
    assert_eq!(s.scrollback_len(), 1);
    assert_eq!(s.scrollback_continuation(), &[false]);
    assert_eq!(s.text(), "fghij\nklmno");
    // New screen row 0 continues the scrollback line.
    assert_eq!(s.line_continuation(), &[true, true]);
    assert_eq!(s.text_with_scrollback(), "abcde\nfghij\nklmno");

    // Reflowing to 4 cols turns the single logical line into 4 rows; the
    // scrollback line itself is a continuation of nothing (first in stream).
    s.resize(4, 4);
    assert_eq!(s.text_with_scrollback(), "abcd\nefgh\nijkl\nmno");
    assert_eq!(s.line_continuation()[1..3], [true, true]);
}

#[test]
fn reflow_wrapped_and_explicit_crlf_not_merged() {
    // Wrapped line followed by an explicit CRLF line.
    let mut s = Screen::new(4, 4);
    feed(&mut s, "abcdef\r\ngh");
    assert_eq!(row(&s, 0), "abcd");
    assert_eq!(row(&s, 1), "ef");
    assert_eq!(row(&s, 2), "gh");
    assert!(s.line_continuation()[1]);
    assert!(!s.line_continuation()[2]);

    s.resize(6, 4);
    assert_eq!(s.text(), "abcdef\ngh\n\n");
    assert!(!s.line_continuation()[1]);

    // Two short explicit lines must not be glued when narrowing.
    let mut s = Screen::new(6, 3);
    feed(&mut s, "ab\r\ncd");
    assert_eq!(s.text(), "ab\ncd\n");
    s.resize(2, 4);
    assert_eq!(s.text(), "ab\ncd\n\n");
    assert!(!s.line_continuation()[1]);
}

#[test]
fn reflow_alt_enter_exit_preserves_main_flags() {
    let mut s = Screen::new(6, 3);
    feed(&mut s, "ABCDEFGHI"); // row0 ABCDEF, row1 GHI cont
    assert_eq!(s.line_continuation(), &[false, true, false]);
    feed(&mut s, "\x1b[?1049h");
    assert_eq!(s.line_continuation(), &[false, false, false]);
    feed(&mut s, "\x1b[?1049l");
    assert_eq!(s.line_continuation(), &[false, true, false]);
    s.resize(4, 5);
    assert_eq!(row(&s, 0), "ABCD");
    assert_eq!(row(&s, 1), "EFGH");
    assert_eq!(row(&s, 2), "I");
    assert_eq!(s.line_continuation()[1..3], [true, true]);
}

#[test]
fn reflow_erases_clear_continuation_flags() {
    // ED 2 clears screen flags.
    let mut s = Screen::new(4, 3);
    feed(&mut s, "abcdefgh");
    assert!(s.line_continuation()[1]);
    feed(&mut s, "\x1b[2J");
    assert_eq!(s.line_continuation(), &[false, false, false]);

    // EL 2 on the first row clears the link to the second row.
    let mut s = Screen::new(4, 3);
    feed(&mut s, "abcdef");
    assert!(s.line_continuation()[1]);
    feed(&mut s, "\x1b[1;1H\x1b[2K");
    assert!(!s.line_continuation()[1]);

    // Delete lines / insert lines shift flags with the rows.
    let mut s = Screen::new(4, 4);
    feed(&mut s, "abcdefghi"); // rows: abcd, efgh(cont), i(cont)
    feed(&mut s, "\x1b[2;1H\x1b[M"); // delete row 1: efgh gone, row1 = i(cont->?)
    // New row 1 is old row 2, whose predecessor was deleted -> not a continuation.
    assert!(!s.line_continuation()[1]);
    assert_eq!(row(&s, 0), "abcd");
    assert_eq!(row(&s, 1), "i");

    // ED 3 clears scrollback and its flags together.
    let mut s = Screen::new(6, 2);
    feed(&mut s, "AAAAAABBBBBBCCCCCCDDDDDD");
    assert_eq!(s.scrollback_continuation(), &[false, true]);
    feed(&mut s, "\x1b[3J");
    assert_eq!(s.scrollback_len(), 0);
    assert!(s.scrollback_continuation().is_empty());
}

#[test]
fn reflow_reset_and_restore_lines_have_no_flags() {
    let mut s = Screen::new(4, 3);
    feed(&mut s, "abcdef");
    assert!(s.line_continuation()[1]);
    feed(&mut s, "\x1bc");
    assert_eq!(s.line_continuation(), &[false, false, false]);

    let mut s = Screen::new(6, 2);
    feed(&mut s, "AAAAAABBBBBBCCCCCC");
    s.restore_lines(
        &["old1".into(), "old2".into(), "line1".into(), "line2".into()],
        2,
    );
    assert_eq!(s.scrollback_len(), 2);
    assert_eq!(s.scrollback_continuation(), &[false, false]);
    assert_eq!(s.line_continuation(), &[false, false]);
}

#[test]
fn reflow_resize_tiny_columns_and_rows() {
    for (c1, r1, c2, r2) in [
        (10, 4, 1, 4),
        (1, 4, 10, 4),
        (10, 4, 10, 1),
        (10, 1, 10, 4),
        (5, 3, 2, 2),
        (2, 2, 5, 3),
    ] {
        let mut s = Screen::new(c1, r1);
        feed(&mut s, "hello world 中文 abc");
        s.resize(c2, r2);
        assert_eq!(s.cells().len(), c2 * r2);
        let (r, c) = s.cursor();
        assert!(r < r2 && c < c2, "cursor out of bounds: {r},{c} for {c2}x{r2}");
        assert_eq!(s.scrollback().len(), s.scrollback_continuation().len());
        assert_eq!(s.line_continuation().len(), r2);
        let _ = s.text();
        let _ = s.text_with_scrollback();
        let _ = s.hyperlink_spans();
        // And back.
        s.resize(c1, r1);
        assert_eq!(s.cells().len(), c1 * r1);
        let (r, c) = s.cursor();
        assert!(r < r1 && c < c1);
    }
}
