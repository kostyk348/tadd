use tadd_vt::attrs::*;
use tadd_vt::{Color, Screen};

fn feed(s: &mut Screen, txt: &str) {
    s.feed(txt.as_bytes());
}

fn row(s: &Screen, r: usize) -> String {
    s.row_text(r)
}

// ---------------------------------------------------------------------------
// SGR
// ---------------------------------------------------------------------------

#[test]
fn sgr_basic_colors() {
    let mut s = Screen::new(10, 2);
    feed(&mut s, "\x1b[31;1mX\x1b[0mY");
    let cells = s.cells();
    assert_eq!(cells[0].ch, 'X');
    assert_eq!(cells[0].fg, Color::Indexed(1));
    assert_eq!(cells[0].attrs & BOLD, BOLD);
    assert_eq!(cells[1].ch, 'Y');
    assert_eq!(cells[1].fg, Color::Default);
    assert_eq!(cells[1].attrs, 0);
}

#[test]
fn sgr_attributes_and_off() {
    let mut s = Screen::new(20, 1);
    feed(&mut s, "\x1b[1;2;3;4;5;7;8;9mA");
    let c = s.cells()[0];
    for a in [BOLD, DIM, ITALIC, UNDERLINE, BLINK, REVERSE, HIDDEN, STRIKETHROUGH] {
        assert_eq!(c.attrs & a, a, "attr {a:#x} missing");
    }
    // xterm: SGR 21 is doubly underlined (not bold-off; 22 clears bold/dim).
    feed(&mut s, "\x1b[21mB");
    let b = s.cells()[1];
    assert_eq!(b.attrs & BOLD, BOLD);
    assert_eq!(b.attrs & DIM, DIM);
    assert_eq!(b.attrs & UNDERLINE, UNDERLINE);
    assert_eq!(underline_style(b.attrs), 1);
    feed(&mut s, "\x1b[22;23;24;25;27;28;29mC");
    assert_eq!(s.cells()[2].attrs, 0);
}

#[test]
fn sgr_trailing_empty_params_ignored() {
    // sanguis `sgr_empty_params_trailing`: `CSI 31;m` keeps SGR 31 (the
    // trailing empty parameter is dropped, not treated as SGR 0).
    let mut s = Screen::new(18, 1);
    feed(&mut s, "\x1b[31;mred\x1b[;1mbold\x1b[mX");
    assert_eq!(row(&s, 0), "redboldX");
    let c = s.cells();
    // "red": red fg, no bold.
    assert_eq!(c[0].fg, Color::Indexed(1));
    assert_eq!(c[0].attrs, 0);
    // "bold": leading empty parameter is SGR 0 (fg back to default) + bold.
    assert_eq!(c[3].fg, Color::Default);
    assert_eq!(c[3].attrs & BOLD, BOLD);
    // "X": plain `CSI m` still resets.
    assert_eq!(c[7].fg, Color::Default);
    assert_eq!(c[7].attrs, 0);
}

#[test]
fn sgr_empty_param_forms() {
    // `CSI ;m` = one empty (non-trailing) group -> SGR 0 (reset).
    let mut s = Screen::new(10, 1);
    feed(&mut s, "\x1b[31mA\x1b[;mB");
    assert_eq!(s.cells()[0].fg, Color::Indexed(1));
    assert_eq!(s.cells()[1].fg, Color::Default);

    // `CSI 1;;31m` = 1, empty (-> 0), 31: bold, reset, then red: no bold.
    let mut s = Screen::new(10, 1);
    feed(&mut s, "\x1b[31mA\x1b[1;;31mB");
    assert_eq!(s.cells()[0].fg, Color::Indexed(1));
    assert_eq!(s.cells()[1].fg, Color::Indexed(1));
    assert_eq!(s.cells()[1].attrs & BOLD, 0);
    feed(&mut s, "\x1b[1mC");
    assert_eq!(s.cells()[2].attrs & BOLD, BOLD);

    // `CSI 31;;m`: trailing empty dropped, but the middle empty is SGR 0.
    let mut s = Screen::new(10, 1);
    feed(&mut s, "\x1b[1;31mA\x1b[32;;mB");
    assert_eq!(s.cells()[0].fg, Color::Indexed(1));
    assert_eq!(s.cells()[0].attrs & BOLD, BOLD);
    assert_eq!(s.cells()[1].fg, Color::Default);
    assert_eq!(s.cells()[1].attrs, 0);

    // `CSI m` (no params) resets everything.
    let mut s = Screen::new(10, 1);
    feed(&mut s, "\x1b[1;31mA\x1b[mB");
    assert_eq!(s.cells()[1].fg, Color::Default);
    assert_eq!(s.cells()[1].attrs, 0);
}

#[test]
fn sgr_256_color() {
    let mut s = Screen::new(10, 1);
    feed(&mut s, "\x1b[38;5;196mA\x1b[48;5;21mB");
    assert_eq!(s.cells()[0].fg, Color::Indexed(196));
    assert_eq!(s.cells()[1].bg, Color::Indexed(21));
    assert_eq!(s.cells()[1].fg, Color::Indexed(196));
}

#[test]
fn sgr_truecolor() {
    let mut s = Screen::new(10, 1);
    feed(&mut s, "\x1b[38;2;10;20;30mA\x1b[48;2;200;100;50mB");
    assert_eq!(s.cells()[0].fg, Color::Rgb(10, 20, 30));
    assert_eq!(s.cells()[1].bg, Color::Rgb(200, 100, 50));
}

#[test]
fn sgr_truecolor_colon_form() {
    let mut s = Screen::new(10, 1);
    feed(&mut s, "\x1b[38:2::1:2:3mA\x1b[38:5:42mB");
    assert_eq!(s.cells()[0].fg, Color::Rgb(1, 2, 3));
    assert_eq!(s.cells()[1].fg, Color::Indexed(42));
}

#[test]
fn sgr_bright_and_reset_colors() {
    let mut s = Screen::new(10, 1);
    feed(&mut s, "\x1b[91;104mA\x1b[39;49mB");
    assert_eq!(s.cells()[0].fg, Color::Indexed(9));
    assert_eq!(s.cells()[0].bg, Color::Indexed(12));
    assert_eq!(s.cells()[1].fg, Color::Default);
    assert_eq!(s.cells()[1].bg, Color::Default);
}

// ---------------------------------------------------------------------------
// Cursor movement
// ---------------------------------------------------------------------------

#[test]
fn cursor_cup_and_bounds() {
    let mut s = Screen::new(10, 5);
    feed(&mut s, "\x1b[3;4H");
    assert_eq!(s.cursor(), (2, 3));
    feed(&mut s, "\x1b[99;99H");
    assert_eq!(s.cursor(), (4, 9));
    feed(&mut s, "\x1b[H");
    assert_eq!(s.cursor(), (0, 0));
}

#[test]
fn cursor_relative_moves() {
    let mut s = Screen::new(10, 5);
    feed(&mut s, "\x1b[2;3H"); // (1,2)
    feed(&mut s, "\x1b[2B");
    assert_eq!(s.cursor(), (3, 2));
    feed(&mut s, "\x1b[3A");
    assert_eq!(s.cursor(), (0, 2));
    feed(&mut s, "\x1b[4C");
    assert_eq!(s.cursor(), (0, 6));
    feed(&mut s, "\x1b[99D");
    assert_eq!(s.cursor(), (0, 0));
    feed(&mut s, "\x1b[99B");
    assert_eq!(s.cursor(), (4, 0));
}

#[test]
fn cursor_cha_vpa_cnl_cpl() {
    let mut s = Screen::new(10, 5);
    feed(&mut s, "\x1b[4;5H"); // (3,4)
    feed(&mut s, "\x1b[2G");
    assert_eq!(s.cursor(), (3, 1));
    feed(&mut s, "\x1b[2d");
    assert_eq!(s.cursor(), (1, 1));
    feed(&mut s, "\x1b[2E");
    assert_eq!(s.cursor(), (3, 0));
    feed(&mut s, "\x1b[2F");
    assert_eq!(s.cursor(), (1, 0));
}

// ---------------------------------------------------------------------------
// Erase
// ---------------------------------------------------------------------------

#[test]
fn ed_0_and_1_and_2() {
    let mut s = Screen::new(6, 3);
    feed(&mut s, "abcdef\x1b[2;1Hghi\x1b[3;1Hjkl");
    feed(&mut s, "\x1b[1;3H\x1b[0J");
    assert_eq!(row(&s, 0), "ab");
    assert_eq!(row(&s, 1), "");
    assert_eq!(row(&s, 2), "");

    let mut s = Screen::new(6, 3);
    feed(&mut s, "abcdef\x1b[2;1Hghi\x1b[3;1Hjkl");
    feed(&mut s, "\x1b[1;3H\x1b[1J");
    assert_eq!(row(&s, 0), "   def");
    assert_eq!(row(&s, 1), "ghi");
    assert_eq!(row(&s, 2), "jkl");

    let mut s = Screen::new(6, 3);
    feed(&mut s, "abcdef\x1b[2;1Hghi");
    feed(&mut s, "\x1b[1;3H\x1b[2J");
    assert_eq!(s.text(), "\n\n");
    assert_eq!(s.cursor(), (0, 2));
}

#[test]
fn ed_3_clears_scrollback() {
    let mut s = Screen::new(6, 2);
    feed(&mut s, "one\r\ntwo\r\nthree\r\nfour");
    assert_eq!(s.scrollback_len(), 2);
    feed(&mut s, "\x1b[3J");
    // ED 3 erases saved lines (scrollback) only; visible screen is untouched.
    assert_eq!(s.scrollback_len(), 0);
    assert_eq!(s.text(), "three\nfour");
}

#[test]
fn el_0_1_2() {
    let mut s = Screen::new(8, 1);
    feed(&mut s, "abcdef");
    feed(&mut s, "\x1b[1;3H\x1b[0K");
    assert_eq!(row(&s, 0), "ab");

    let mut s = Screen::new(8, 1);
    feed(&mut s, "abcdef");
    feed(&mut s, "\x1b[1;3H\x1b[1K");
    assert_eq!(row(&s, 0), "   def");

    let mut s = Screen::new(8, 1);
    feed(&mut s, "abcdef");
    feed(&mut s, "\x1b[1;3H\x1b[2K");
    assert_eq!(row(&s, 0), "");
}

#[test]
fn ech_and_wide_partner() {
    let mut s = Screen::new(8, 1);
    feed(&mut s, "abcdef\x1b[1;3H\x1b[2X");
    assert_eq!(row(&s, 0), "ab  ef");

    let mut s = Screen::new(6, 1);
    feed(&mut s, "中a");
    assert_eq!(s.cells()[0].ch, '中');
    assert_eq!(s.cells()[0].attrs & WIDE, WIDE);
    assert_eq!(s.cells()[1].attrs & WIDE_CONT, WIDE_CONT);
    // Erase the continuation cell: partner must be blanked too.
    feed(&mut s, "\x1b[1;2H\x1b[1X");
    assert!(s.cells()[0].is_blank());
    assert!(s.cells()[1].is_blank());
}

// ---------------------------------------------------------------------------
// Insert / delete
// ---------------------------------------------------------------------------

#[test]
fn ich_dch() {
    let mut s = Screen::new(10, 1);
    feed(&mut s, "abcdef\x1b[1;3H\x1b[2@");
    assert_eq!(row(&s, 0), "ab  cdef");
    feed(&mut s, "\x1b[1;3H\x1b[2P");
    assert_eq!(row(&s, 0), "abcdef");
}

#[test]
fn il_dl() {
    let mut s = Screen::new(5, 4);
    feed(&mut s, "r0\r\nr1\r\nr2\r\nr3");
    feed(&mut s, "\x1b[2;1H\x1b[1L");
    assert_eq!(row(&s, 0), "r0");
    assert_eq!(row(&s, 1), "");
    assert_eq!(row(&s, 2), "r1");
    assert_eq!(row(&s, 3), "r2");

    let mut s = Screen::new(5, 4);
    feed(&mut s, "r0\r\nr1\r\nr2\r\nr3");
    feed(&mut s, "\x1b[2;1H\x1b[1M");
    assert_eq!(row(&s, 0), "r0");
    assert_eq!(row(&s, 1), "r2");
    assert_eq!(row(&s, 2), "r3");
    assert_eq!(row(&s, 3), "");
}

// ---------------------------------------------------------------------------
// Scroll regions / SU / SD
// ---------------------------------------------------------------------------

#[test]
fn scroll_region_su_sd() {
    let mut s = Screen::new(4, 3);
    feed(&mut s, "a\r\nb\r\nc");
    feed(&mut s, "\x1b[1;2r"); // region rows 0..=1
    assert_eq!(s.cursor(), (0, 0));
    feed(&mut s, "\x1b[1S");
    assert_eq!(row(&s, 0), "b");
    assert_eq!(row(&s, 1), "");
    assert_eq!(row(&s, 2), "c");
    // Region starts at row 0 on the main screen, so its top line is pushed
    // to scrollback.
    assert_eq!(s.scrollback_len(), 1);
    feed(&mut s, "\x1b[1T");
    assert_eq!(row(&s, 0), "");
    assert_eq!(row(&s, 1), "b");
    assert_eq!(row(&s, 2), "c");
}

#[test]
fn stbm_moves_cursor_home_and_lf_scrolls_region() {
    let mut s = Screen::new(4, 4);
    feed(&mut s, "top");
    feed(&mut s, "\x1b[2;3r"); // region rows 1..=2
    assert_eq!(s.cursor(), (0, 0));
    feed(&mut s, "\x1b[3;1HQ\r\nW\r\nE");
    assert_eq!(row(&s, 0), "top");
    assert_eq!(row(&s, 1), "W");
    assert_eq!(row(&s, 2), "E");
}

// ---------------------------------------------------------------------------
// Scrollback
// ---------------------------------------------------------------------------

#[test]
fn scrollback_main_scroll() {
    let mut s = Screen::new(6, 2);
    feed(&mut s, "one\r\ntwo\r\nthree\r\nfour");
    assert_eq!(s.scrollback_len(), 2);
    assert_eq!(s.row_text(0), "three");
    assert_eq!(s.row_text(1), "four");
    let sb = s.text_with_scrollback();
    assert_eq!(sb, "one\ntwo\nthree\nfour");
}

#[test]
fn no_scrollback_in_alt_screen() {
    let mut s = Screen::new(6, 2);
    feed(&mut s, "\x1b[?1049h");
    feed(&mut s, "a\r\nb\r\nc\r\nd");
    assert!(s.alt_screen());
    assert_eq!(s.scrollback_len(), 0);
    feed(&mut s, "\x1b[?1049l");
    assert!(!s.alt_screen());
    assert_eq!(s.scrollback_len(), 0);
}

#[test]
fn scrollback_cap() {
    let mut s = Screen::new(2, 1);
    // Push more lines than the cap by scrolling: one full screen per wrap line.
    for _ in 0..(tadd_vt::SCROLLBACK_CAP + 10) {
        feed(&mut s, "x\r\n");
    }
    assert!(s.scrollback_len() <= tadd_vt::SCROLLBACK_CAP);
    assert_eq!(s.scrollback_len(), tadd_vt::SCROLLBACK_CAP);
}

// ---------------------------------------------------------------------------
// Alt screen
// ---------------------------------------------------------------------------

#[test]
fn alt_1049_save_and_restore() {
    let mut s = Screen::new(10, 3);
    feed(&mut s, "main\x1b[2;3H"); // cursor (1,2)
    feed(&mut s, "\x1b[?1049h");
    assert!(s.alt_screen());
    assert_eq!(s.text(), "\n\n");
    assert_eq!(s.cursor(), (1, 2));
    feed(&mut s, "ALT");
    assert_eq!(row(&s, 1), "  ALT");
    feed(&mut s, "\x1b[?1049l");
    assert!(!s.alt_screen());
    assert_eq!(row(&s, 0), "main");
    assert_eq!(s.cursor(), (1, 2));
}

#[test]
fn alt_47_and_1047_modes() {
    for mode in ["47", "1047"] {
        let mut s = Screen::new(6, 2);
        feed(&mut s, "main");
        feed(&mut s, &format!("\x1b[?{mode}h"));
        assert!(s.alt_screen());
        feed(&mut s, "\x1b[1;1Halt");
        assert_eq!(row(&s, 0), "alt");
        feed(&mut s, &format!("\x1b[?{mode}l"));
        assert!(!s.alt_screen());
        assert_eq!(row(&s, 0), "main");
    }
}

// ---------------------------------------------------------------------------
// Save / restore cursor
// ---------------------------------------------------------------------------

#[test]
fn decsc_decrc_restores_pos_and_pen() {
    let mut s = Screen::new(10, 4);
    feed(&mut s, "\x1b[2;4H\x1b[31m\x1b[1m\x1b7");
    feed(&mut s, "\x1b[0m\x1b[4;1Hx");
    assert_eq!(s.cursor(), (3, 1));
    feed(&mut s, "\x1b8Y");
    assert_eq!(s.cursor(), (1, 4));
    let cell = s.cells()[1 * 10 + 3];
    assert_eq!(cell.ch, 'Y');
    assert_eq!(cell.fg, Color::Indexed(1));
    assert_eq!(cell.attrs & BOLD, BOLD);
}

#[test]
fn csi_s_u_save_restore() {
    let mut s = Screen::new(10, 4);
    feed(&mut s, "\x1b[3;5H\x1b[s\x1b[1;1H\x1b[uZ");
    let (r, c) = s.cursor();
    assert_eq!((r, c), (2, 5));
    assert_eq!(s.cells()[2 * 10 + 4].ch, 'Z');
}

// ---------------------------------------------------------------------------
// Autowrap
// ---------------------------------------------------------------------------

#[test]
fn autowrap_pending_and_next_char_wrap() {
    let mut s = Screen::new(4, 2);
    feed(&mut s, "abcd");
    assert_eq!(row(&s, 0), "abcd");
    assert_eq!(s.cursor(), (0, 3));
    feed(&mut s, "e");
    assert_eq!(row(&s, 0), "abcd");
    assert_eq!(row(&s, 1), "e");
    assert_eq!(s.cursor(), (1, 1));
}

#[test]
fn lf_cr_reset_wrap_pending() {
    let mut s = Screen::new(4, 2);
    feed(&mut s, "abcd\nx");
    assert_eq!(row(&s, 0), "abcd");
    // LF keeps the column, so 'x' overwrites the last column of row 1.
    assert_eq!(row(&s, 1), "   x");
}

#[test]
fn decawm_off_overwrites_last_col() {
    let mut s = Screen::new(4, 1);
    feed(&mut s, "\x1b[?7l");
    feed(&mut s, "abcd");
    assert_eq!(row(&s, 0), "abcd");
    feed(&mut s, "ef");
    // Without autowrap every further character overwrites the last column.
    assert_eq!(row(&s, 0), "abcf");
}

#[test]
fn decawm_toggle_midline_keeps_pending_wrap() {
    // sanguis `decawm_toggle_midline`: 5x2 input "ab\x1b[?7lcdefg\x1b[?7hhi".
    // While autowrap is off the pending-wrap flag stays latched after the
    // last column is written, so after `?7h` the next char wraps to row 2.
    let mut s = Screen::new(5, 2);
    feed(&mut s, "ab\x1b[?7lcdefg\x1b[?7hhi");
    assert_eq!(row(&s, 0), "abcdg");
    assert_eq!(row(&s, 1), "hi");
    assert_eq!(s.cursor(), (1, 2));
}

#[test]
fn scroll_on_wrap_pushes_scrollback() {
    let mut s = Screen::new(4, 1);
    feed(&mut s, "abcd");
    feed(&mut s, "e");
    assert_eq!(row(&s, 0), "e");
    assert_eq!(s.scrollback_len(), 1);
    assert_eq!(s.row_text(0), "e");
    let sb = s.scrollback();
    let line: String = sb[0].iter().map(|c| c.ch).collect();
    assert_eq!(line, "abcd");
}

// ---------------------------------------------------------------------------
// Wide characters
// ---------------------------------------------------------------------------

#[test]
fn wide_cjk_cells() {
    let mut s = Screen::new(6, 2);
    feed(&mut s, "中a");
    let cells = s.cells();
    assert_eq!(cells[0].ch, '中');
    assert_eq!(cells[0].attrs & WIDE, WIDE);
    assert_eq!(cells[1].ch, ' ');
    assert_eq!(cells[1].attrs & WIDE_CONT, WIDE_CONT);
    assert_eq!(cells[2].ch, 'a');
    assert_eq!(s.cursor(), (0, 3));
    assert_eq!(row(&s, 0), "中a");
}

#[test]
fn wide_char_wraps_from_last_column() {
    let mut s = Screen::new(3, 2);
    feed(&mut s, "ab");
    assert_eq!(s.cursor(), (0, 2));
    feed(&mut s, "中");
    assert_eq!(row(&s, 0), "ab");
    assert_eq!(row(&s, 1), "中");
    assert_eq!(s.cells()[3].attrs & WIDE, WIDE);
    assert_eq!(s.cells()[4].attrs & WIDE_CONT, WIDE_CONT);
}

#[test]
fn wide_char_overwrite_clears_partner() {
    let mut s = Screen::new(6, 1);
    feed(&mut s, "中");
    feed(&mut s, "\x1b[1;1Hx");
    assert_eq!(s.cells()[0].ch, 'x');
    assert!(s.cells()[1].is_blank());
    assert_eq!(row(&s, 0), "x");
}

#[test]
fn combining_char_ignored() {
    let mut s = Screen::new(6, 1);
    feed(&mut s, "e\u{0301}x");
    assert_eq!(row(&s, 0), "ex");
    assert_eq!(s.cursor(), (0, 2));
}

// ---------------------------------------------------------------------------
// UTF-8
// ---------------------------------------------------------------------------

#[test]
fn utf8_split_byte_by_byte() {
    let mut s = Screen::new(20, 1);
    let text = "Привет, мир!";
    for b in text.as_bytes() {
        s.feed(&[*b]);
    }
    assert_eq!(row(&s, 0), text);
}

#[test]
fn utf8_split_mid_sequence_across_feeds() {
    let mut s = Screen::new(10, 1);
    let bytes = "Ёж".as_bytes(); // Ё is 2 bytes in UTF-8
    s.feed(&bytes[..1]);
    assert_eq!(s.cursor(), (0, 0));
    s.feed(&bytes[1..2]);
    assert_eq!(row(&s, 0), "Ё");
    s.feed(&bytes[2..]);
    assert_eq!(row(&s, 0), "Ёж");
}

#[test]
fn utf8_invalid_replaced_with_fffd() {
    let mut s = Screen::new(10, 1);
    s.feed(&[0xff]);
    assert_eq!(s.cells()[0].ch, '\u{fffd}');
    s.feed(&[0xd0]); // start of 2-byte sequence
    s.feed(b"a"); // invalid continuation
    assert_eq!(s.cells()[1].ch, '\u{fffd}');
    assert_eq!(s.cells()[2].ch, 'a');
    assert_eq!(s.cursor(), (0, 3));
}

#[test]
fn utf8_incomplete_at_control_byte_flushed() {
    let mut s = Screen::new(10, 1);
    s.feed(&[0xd0]);
    s.feed(b"\x07");
    assert_eq!(s.cells()[0].ch, '\u{fffd}');
    assert!(s.take_bell());
}

// ---------------------------------------------------------------------------
// Responses: DSR / DA
// ---------------------------------------------------------------------------

#[test]
fn dsr_6n_reports_cursor() {
    let mut s = Screen::new(10, 5);
    feed(&mut s, "\x1b[3;4H\x1b[6n");
    assert_eq!(s.take_responses(), b"\x1b[3;4R");
    feed(&mut s, "\x1b[6n");
    assert_eq!(s.take_responses(), b"\x1b[3;4R");
}

#[test]
fn dsr_5n_ok() {
    let mut s = Screen::new(10, 5);
    feed(&mut s, "\x1b[5n");
    assert_eq!(s.take_responses(), b"\x1b[0n");
}

#[test]
fn da1_and_da2() {
    let mut s = Screen::new(10, 5);
    feed(&mut s, "\x1b[c");
    assert_eq!(s.take_responses(), b"\x1b[?62;22c");
    feed(&mut s, "\x1b[0c");
    assert_eq!(s.take_responses(), b"\x1b[?62;22c");
    feed(&mut s, "\x1b[>c");
    assert_eq!(s.take_responses(), b"\x1b[>1;10;0c");
    feed(&mut s, "\x1b[>0c");
    assert_eq!(s.take_responses(), b"\x1b[>1;10;0c");
}

// ---------------------------------------------------------------------------
// OSC
// ---------------------------------------------------------------------------

#[test]
fn osc_title_bel_and_st() {
    let mut s = Screen::new(10, 2);
    feed(&mut s, "\x1b]0;hello\x07");
    assert_eq!(s.title(), "hello");
    feed(&mut s, "\x1b]2;world\x1b\\");
    assert_eq!(s.title(), "world");
    // OSC must not print to the screen.
    assert_eq!(s.text(), "\n");
}

#[test]
fn osc_title_split_across_feeds() {
    let mut s = Screen::new(10, 2);
    feed(&mut s, "\x1b]2;ки");
    feed(&mut s, "риллица\x1b");
    feed(&mut s, "\\");
    assert_eq!(s.title(), "кириллица");
}

#[test]
fn osc7_cwd() {
    let mut s = Screen::new(10, 2);
    feed(&mut s, "\x1b]7;file://localhost/tmp/work\x07");
    assert_eq!(s.cwd(), Some("/tmp/work"));
    feed(&mut s, "\x1b]7;/home/user\x1b\\");
    assert_eq!(s.cwd(), Some("/home/user"));
}

#[test]
fn osc133_markers() {
    let mut s = Screen::new(10, 2);
    assert_eq!(s.last_osc133(), None);
    feed(&mut s, "\x1b]133;A\x07");
    assert_eq!(s.last_osc133(), Some("A"));
    feed(&mut s, "\x1b]133;D;0\x1b\\");
    assert_eq!(s.last_osc133(), Some("D;0"));
}

#[test]
fn osc_8_and_52_ignored() {
    let mut s = Screen::new(10, 2);
    feed(
        &mut s,
        "\x1b]8;;https://example.com\x07link\x1b]8;;\x07",
    );
    assert_eq!(s.text().trim_end(), "link");
    feed(&mut s, "\x1b]52;c;SGVsbG8=\x07");
    assert_eq!(s.title(), "");
    assert_eq!(s.cwd(), None);
    assert_eq!(s.text().trim_end(), "link");
}

// ---------------------------------------------------------------------------
// Modes & controls
// ---------------------------------------------------------------------------

#[test]
fn bracketed_paste_mode() {
    let mut s = Screen::new(10, 2);
    feed(&mut s, "\x1b[?2004h");
    assert!(s.bracketed_paste());
    feed(&mut s, "\x1b[?2004l");
    assert!(!s.bracketed_paste());
}

#[test]
fn app_cursor_keys_mode() {
    let mut s = Screen::new(10, 2);
    feed(&mut s, "\x1b[?1h");
    assert!(s.app_cursor_keys());
    feed(&mut s, "\x1b[?1l");
    assert!(!s.app_cursor_keys());
}

#[test]
fn mouse_mode_bitmask() {
    let mut s = Screen::new(10, 2);
    feed(&mut s, "\x1b[?1000h");
    assert_eq!(s.mouse_mode(), 1);
    feed(&mut s, "\x1b[?1002h");
    assert_eq!(s.mouse_mode(), 3);
    feed(&mut s, "\x1b[?1003h");
    assert_eq!(s.mouse_mode(), 7);
    feed(&mut s, "\x1b[?1006h");
    assert_eq!(s.mouse_mode(), 15);
    feed(&mut s, "\x1b[?1000l");
    assert_eq!(s.mouse_mode(), 14);
    feed(&mut s, "\x1b[?1002l\x1b[?1003l\x1b[?1006l");
    assert_eq!(s.mouse_mode(), 0);
    // RIS clears the mouse-reporting bits too.
    feed(&mut s, "\x1b[?1000h\x1b[?1006h");
    assert_eq!(s.mouse_mode(), 9);
    feed(&mut s, "\x1bc");
    assert_eq!(s.mouse_mode(), 0);
    // Combined DECSET/DECRST in one sequence.
    feed(&mut s, "\x1b[?1000;1006h");
    assert_eq!(s.mouse_mode(), 9);
    feed(&mut s, "\x1b[?1000;1006l");
    assert_eq!(s.mouse_mode(), 0);
}

#[test]
fn cursor_visible_mode_25() {
    let mut s = Screen::new(10, 2);
    assert!(s.cursor_visible());
    feed(&mut s, "\x1b[?25l");
    assert!(!s.cursor_visible());
    feed(&mut s, "\x1b[?25h");
    assert!(s.cursor_visible());
}

#[test]
fn synchronized_output_mode() {
    let mut s = Screen::new(10, 2);
    assert!(!s.synchronized_output());
    feed(&mut s, "\x1b[?2026h");
    assert!(s.synchronized_output());
    feed(&mut s, "\x1b[?2026l");
    assert!(!s.synchronized_output());
}

#[test]
fn bell_take_once() {
    let mut s = Screen::new(10, 2);
    assert!(!s.take_bell());
    feed(&mut s, "\x07");
    assert!(s.take_bell());
    assert!(!s.take_bell());
    feed(&mut s, "\x1b]0;x\x07");
    assert!(!s.take_bell(), "OSC BEL must not ring the bell");
}

#[test]
fn tab_stops_every_8() {
    let mut s = Screen::new(20, 1);
    feed(&mut s, "a\tb");
    assert_eq!(s.cells()[0].ch, 'a');
    assert_eq!(s.cells()[8].ch, 'b');
    feed(&mut s, "\tX");
    assert_eq!(s.cells()[16].ch, 'X');
    feed(&mut s, "\tZ");
    assert_eq!(s.cells()[19].ch, 'Z', "tab clamps to last column");
}

#[test]
fn bs_cr_lf_nel_ind_ri() {
    let mut s = Screen::new(6, 4);
    feed(&mut s, "abc\x08X");
    assert_eq!(row(&s, 0), "abX");

    let mut s = Screen::new(6, 4);
    feed(&mut s, "a\rb\nc");
    assert_eq!(row(&s, 0), "b");
    assert_eq!(row(&s, 1), " c");

    let mut s = Screen::new(6, 4);
    feed(&mut s, "a\x1bEb");
    assert_eq!(row(&s, 0), "a");
    assert_eq!(row(&s, 1), "b");
    assert_eq!(s.cursor(), (1, 1));

    let mut s = Screen::new(6, 4);
    feed(&mut s, "ab\x1bDc");
    assert_eq!(row(&s, 0), "ab");
    assert_eq!(row(&s, 1), "  c");

    // RI at the top of the region scrolls content down.
    let mut s = Screen::new(4, 2);
    feed(&mut s, "top");
    feed(&mut s, "\x1b[1;1H\x1bM");
    assert_eq!(row(&s, 0), "");
    assert_eq!(row(&s, 1), "top");
}

#[test]
fn so_si_nul_ignored() {
    let mut s = Screen::new(6, 1);
    feed(&mut s, "a\x0e\x0f\x00b");
    assert_eq!(row(&s, 0), "ab");
}

// ---------------------------------------------------------------------------
// Parser edge cases
// ---------------------------------------------------------------------------

#[test]
fn c0_inside_csi_executes_and_continues() {
    let mut s = Screen::new(6, 3);
    feed(&mut s, "[2\x07;3HX");
    assert!(s.take_bell());
    assert_eq!(s.cursor(), (1, 3));
    assert_eq!(s.cells()[1 * 6 + 2].ch, 'X');
}

#[test]
fn can_and_sub_cancel_csi() {
    for cancel in [0x18u8, 0x1au8] {
        let mut s = Screen::new(6, 3);
        let mut bytes = b"\x1b[2;3".to_vec();
        bytes.push(cancel);
        bytes.push(b'H');
        s.feed(&bytes);
        assert_eq!(s.cursor(), (0, 1), "cancel {cancel:#x}");
        assert_eq!(s.cells()[0].ch, 'H');
    }
}

#[test]
fn esc_inside_csi_starts_new_sequence() {
    let mut s = Screen::new(6, 3);
    feed(&mut s, "\x1b[2;\x1b[1;2H");
    assert_eq!(s.cursor(), (0, 1));
}

#[test]
fn split_csi_across_feeds() {
    let mut s = Screen::new(6, 3);
    feed(&mut s, "\x1b");
    feed(&mut s, "[3");
    feed(&mut s, "1");
    feed(&mut s, "m");
    feed(&mut s, "K");
    let c = s.cells()[0];
    assert_eq!(c.ch, 'K');
    assert_eq!(c.fg, Color::Indexed(1));
    assert_eq!(s.cursor(), (0, 1));
}

#[test]
fn osc_aborted_by_esc_starts_new_sequence() {
    let mut s = Screen::new(6, 2);
    feed(&mut s, "\x1b]0;bad\x1b[2;1Hok");
    assert_eq!(s.title(), "");
    assert_eq!(row(&s, 1), "ok");
}

#[test]
fn osc_cancelled_by_can() {
    let mut s = Screen::new(6, 2);
    feed(&mut s, "\x1b]0;bad\x18ok");
    assert_eq!(s.title(), "");
    assert_eq!(row(&s, 0), "ok");
}

#[test]
fn dcs_payload_ignored_until_st() {
    let mut s = Screen::new(10, 2);
    feed(&mut s, "\x1bPqdata;123\x1b\\ok");
    assert_eq!(row(&s, 0), "ok");
}

#[test]
fn rep_repeats_last_char() {
    let mut s = Screen::new(10, 1);
    feed(&mut s, "a\x1b[3b");
    assert_eq!(row(&s, 0), "aaaa");
}

#[test]
fn rep_many_clamps_like_pkg_vt() {
    // sanguis `rep_many_clamps`: 8x1, `a CSI 20 b`: clamped to 12 repeats
    // (2*rows*cols=16, stepped down by cols until <= cap), so 13 chars total:
    // one full line to scrollback, "aaaaa" left on screen.
    let mut s = Screen::new(8, 1);
    feed(&mut s, "a\x1b[20b");
    assert_eq!(row(&s, 0), "aaaaa");
    assert_eq!(s.cursor(), (0, 5));
    assert_eq!(s.scrollback_len(), 1);
    let sb = s.scrollback();
    let line: String = sb[0].iter().map(|c| c.ch).collect();
    assert_eq!(line, "aaaaaaaa");

    // Boundary: at 2*rows*cols the count is honoured as-is.
    let mut s = Screen::new(8, 1);
    feed(&mut s, "a\x1b[16b");
    assert_eq!(row(&s, 0), "a");
    assert_eq!(s.scrollback_len(), 2);

    // One over: steps down by cols to 9 repeats.
    let mut s = Screen::new(8, 1);
    feed(&mut s, "a\x1b[17b");
    assert_eq!(row(&s, 0), "aa");
    assert_eq!(s.scrollback_len(), 1);

    // 5x2: cap 20; n=21 -> 16 repeats -> screen "aaaaa\naa", cursor (1,2).
    let mut s = Screen::new(5, 2);
    feed(&mut s, "a\x1b[21b");
    assert_eq!(row(&s, 0), "aaaaa");
    assert_eq!(row(&s, 1), "aa");
    assert_eq!(s.cursor(), (1, 2));
}

#[test]
fn dec_mode_set_reset_multiple_params() {
    let mut s = Screen::new(10, 2);
    feed(&mut s, "\x1b[?1;2004;25h");
    assert!(s.app_cursor_keys());
    assert!(s.bracketed_paste());
    assert!(s.cursor_visible());
    feed(&mut s, "\x1b[?1;2004;25l");
    assert!(!s.app_cursor_keys());
    assert!(!s.bracketed_paste());
    assert!(!s.cursor_visible());
}

// ---------------------------------------------------------------------------
// Reset / resize
// ---------------------------------------------------------------------------

#[test]
fn reset_ris_clears_everything() {
    let mut s = Screen::new(6, 2);
    feed(&mut s, "\x1b]2;win-title\x07\x1b]1;icon-title\x07\x1b]7;/tmp/wd\x1b\\");
    feed(&mut s, "abc\x1b[?1049hALT\x1b[1;31m\x1b[?1006h\x1b[?2004h");
    feed(&mut s, "\x1b[?1h");
    feed(&mut s, "\x1b[?1049l");
    feed(&mut s, "x\r\ny\r\nz");
    assert_eq!(s.title(), "win-title");
    assert_eq!(s.icon_title(), "icon-title");
    assert_eq!(s.cwd(), Some("/tmp/wd"));
    assert!(s.scrollback_len() > 0);
    feed(&mut s, "\x1bc");
    // RIS clears metadata too (sanguis `ris_clears_title_cwd`).
    assert_eq!(s.title(), "");
    assert_eq!(s.icon_title(), "");
    assert_eq!(s.cwd(), None);
    assert!(!s.alt_screen());
    assert_eq!(s.text(), "\n");
    assert_eq!(s.cursor(), (0, 0));
    assert!(s.cursor_visible());
    assert_eq!(s.mouse_mode(), 0);
    assert!(!s.bracketed_paste());
    assert!(!s.app_cursor_keys());
    assert_eq!(s.scrollback_len(), 0);
    let c = s.cells()[0];
    assert_eq!(c.fg, Color::Default);
    assert_eq!(c.bg, Color::Default);
    assert_eq!(c.attrs, 0);
}

#[test]
fn resize_preserves_and_clips_content() {
    let mut s = Screen::new(4, 2);
    feed(&mut s, "abcd\r\nef");
    assert_eq!(s.text(), "abcd\nef");
    // S6 reflow: the 4-char explicit line re-wraps at width 2 ("ab" / "cd")
    // and the cursor stays after "ef".
    s.resize(2, 3);
    assert_eq!(s.cols(), 2);
    assert_eq!(s.rows(), 3);
    assert_eq!(s.text(), "ab\ncd\nef");
    // "ef" fills the 2 columns, so the cursor sits on the last cell with a
    // pending wrap.
    assert_eq!(s.cursor(), (2, 1));

    // Growing preserves the full width of the original content.
    let mut s = Screen::new(4, 2);
    feed(&mut s, "abcd\r\nef");
    s.resize(6, 3);
    assert_eq!(s.text(), "abcd\nef\n");

    let (r, c) = s.cursor();
    assert!(r < s.rows());
    assert!(c < s.cols());
}

#[test]
fn resize_resets_alt_screen() {
    let mut s = Screen::new(4, 2);
    feed(&mut s, "\x1b[?1049h");
    assert!(s.alt_screen());
    s.resize(6, 3);
    assert!(!s.alt_screen());
}

#[test]
fn resize_resets_scroll_region() {
    let mut s = Screen::new(6, 4);
    feed(&mut s, "top\x1b[2;3r");
    s.resize(6, 5);
    // Region must be full screen after resize: scrolling at the bottom line
    // pushes the top line into scrollback.
    feed(&mut s, "\x1b[5;1Ha\nb");
    assert_eq!(s.scrollback_len(), 1);
    assert_eq!(row(&s, 4), " b");
}

// ---------------------------------------------------------------------------
// Fuzz-ish safety
// ---------------------------------------------------------------------------

#[test]
fn random_bytes_no_panic() {
    let mut seed: u64 = 0x1234_5678_9abc_def0;
    let mut next = || -> u8 {
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        (seed >> 33) as u8
    };
    for size in [(1usize, 1usize), (5, 3), (13, 7), (80, 24)] {
        let mut s = Screen::new(size.0, size.1);
        for chunk in 0..200 {
            let len = (next() as usize) % 64;
            let mut buf = Vec::with_capacity(len);
            for _ in 0..len {
                let b = next();
                buf.push(b);
            }
            if chunk % 3 == 0 {
                // Bias towards escape-sequence alphabet to hit parser paths.
                buf.clear();
                for _ in 0..48 {
                    let b = next();
                    let c = match b % 10 {
                        0 => b'\x1b',
                        1 => b'[',
                        2 => b';',
                        3 => b'0' + (next() % 10),
                        4 => b'm',
                        5 => b']',
                        6 => 0x07,
                        7 => 0x18,
                        8 => b'\\',
                        _ => b,
                    };
                    buf.push(c);
                }
            }
            s.feed(&buf);
            let _ = s.text();
            let _ = s.text_with_scrollback();
            let _ = s.take_responses();
            let _ = s.take_bell();
            let _ = s.cursor();
            assert_eq!(s.cells().len(), s.cols() * s.rows());
        }
    }
}

#[test]
fn fuzz_large_params_no_panic() {
    let mut s = Screen::new(8, 4);
    feed(
        &mut s,
        "\x1b[99999999999;99999999999H\x1b[999999999S\x1b[999999999T\x1b[999999999L\x1b[999999999M",
    );
    feed(&mut s, "\x1b[4294967295b\x1b[999999999@\x1b[999999999P\x1b[999999999X");
    feed(&mut s, "\x1b[999;999r\x1b[38;2;999999999;999999999;999999999mQ");
    let (r, c) = s.cursor();
    assert!(r < s.rows());
    assert!(c < s.cols());
    assert_eq!(s.cells().len(), 8 * 4);
}

// ---------------------------------------------------------------------------
// S4: underline styles, strike, DECSCUSR, kitty keyboard, OSC 8
// ---------------------------------------------------------------------------

#[test]
fn sgr_underline_styles() {
    let mut s = Screen::new(20, 1);
    feed(
        &mut s,
        "\x1b[4:1mA\x1b[4:2mB\x1b[4:3mC\x1b[4:4mD\x1b[4:5mE\x1b[4mF",
    );
    let cells = s.cells();
    // SGR 4:1..4:5 -> internal style codes 0..4 (single..dashed); plain 4 -> single.
    let styles = [0u8, 1, 2, 3, 4, 0];
    for (i, want) in styles.iter().enumerate() {
        let a = cells[i].attrs;
        assert_eq!(a & UNDERLINE, UNDERLINE, "cell {i} missing UNDERLINE");
        assert_eq!(underline_style(a), *want, "cell {i} style");
        assert!(a & !(UNDERLINE | UNDERLINE_STYLE_MASK) == 0);
    }
    // 4:0 turns underline off, as does 24 (clearing both bit and style).
    feed(&mut s, "\x1b[4:3mG\x1b[4:0mH\x1b[4:5mI\x1b[24mJ");
    let cells = s.cells();
    assert_eq!(cells[6].attrs & UNDERLINE, UNDERLINE);
    assert_eq!(underline_style(cells[6].attrs), 2);
    assert_eq!(cells[7].attrs & UNDERLINE, 0);
    assert_eq!(underline_style(cells[7].attrs), 0);
    assert_eq!(cells[8].attrs & UNDERLINE, UNDERLINE);
    assert_eq!(underline_style(cells[8].attrs), 4);
    assert_eq!(cells[9].attrs, 0);
    assert_eq!(with_underline_style(0, 2) & UNDERLINE_STYLE_MASK, 2 << 10);
    assert_eq!(underline_style(with_underline_style(0xffff, 7)), 7);
}

#[test]
fn sgr_strike_on_off_separately_from_underline() {
    let mut s = Screen::new(20, 1);
    feed(&mut s, "\x1b[9mA\x1b[4:3;9mB\x1b[29mC\x1b[24mD");
    let cells = s.cells();
    assert_eq!(cells[0].attrs & STRIKETHROUGH, STRIKETHROUGH);
    assert_eq!(cells[0].attrs & UNDERLINE, 0);
    assert_eq!(cells[1].attrs & STRIKETHROUGH, STRIKETHROUGH);
    assert_eq!(underline_style(cells[1].attrs), 2);
    assert_eq!(cells[2].attrs & STRIKETHROUGH, 0);
    assert_eq!(cells[2].attrs & UNDERLINE, UNDERLINE);
    assert!(cells[3].attrs == 0);
}

#[test]
fn decscusr_cursor_shapes_and_resets() {
    let mut s = Screen::new(10, 2);
    assert_eq!(s.cursor_shape(), 0);
    feed(&mut s, "\x1b[2 q");
    assert_eq!(s.cursor_shape(), 2);
    feed(&mut s, "\x1b[3 q");
    assert_eq!(s.cursor_shape(), 3);
    feed(&mut s, "\x1b[6 q");
    assert_eq!(s.cursor_shape(), 6);
    feed(&mut s, "\x1b[ q");
    assert_eq!(s.cursor_shape(), 0);
    feed(&mut s, "\x1b[5 q");
    assert_eq!(s.cursor_shape(), 5);
    feed(&mut s, "\x1b[9 q");
    assert_eq!(s.cursor_shape(), 0, "out-of-range falls back to default");
    // `CSI 2 q` without the space is not DECSCUSR.
    feed(&mut s, "\x1b[2 q\x1b[2q");
    assert_eq!(s.cursor_shape(), 2);
    // RIS resets.
    feed(&mut s, "\x1bc");
    assert_eq!(s.cursor_shape(), 0);
    // DECSTR resets.
    feed(&mut s, "\x1b[4 q");
    assert_eq!(s.cursor_shape(), 4);
    feed(&mut s, "\x1b[!p");
    assert_eq!(s.cursor_shape(), 0);
    // Split across feeds.
    feed(&mut s, "\x1b[3");
    feed(&mut s, " q");
    assert_eq!(s.cursor_shape(), 3);
}

#[test]
fn kitty_keyboard_push_pop_set_query() {
    let mut s = Screen::new(10, 2);
    assert_eq!(s.kitty_flags(), 0);
    feed(&mut s, "\x1b[>1u");
    assert_eq!(s.kitty_flags(), 1);
    feed(&mut s, "\x1b[>3u");
    assert_eq!(s.kitty_flags(), 3);
    feed(&mut s, "\x1b[<u");
    assert_eq!(s.kitty_flags(), 1);
    feed(&mut s, "\x1b[<1u");
    assert_eq!(s.kitty_flags(), 0);
    feed(&mut s, "\x1b[<1u");
    assert_eq!(s.kitty_flags(), 0, "pop on empty stack leaves flags at 0");
    // set (mode 1 default), add (2), remove (3)
    feed(&mut s, "\x1b[=5u");
    assert_eq!(s.kitty_flags(), 5);
    feed(&mut s, "\x1b[=8;2u");
    assert_eq!(s.kitty_flags(), 13);
    feed(&mut s, "\x1b[=4;3u");
    assert_eq!(s.kitty_flags(), 9);
    feed(&mut s, "\x1b[=2;1u");
    assert_eq!(s.kitty_flags(), 2);
    // query -> CSI ? flags u
    let _ = s.take_responses();
    feed(&mut s, "\x1b[?u");
    assert_eq!(s.take_responses(), b"\x1b[?2u".to_vec());
    // split across feeds
    feed(&mut s, "\x1b[>");
    feed(&mut s, "7");
    feed(&mut s, "u");
    assert_eq!(s.kitty_flags(), 7);
    feed(&mut s, "\x1b[?u");
    assert_eq!(s.take_responses(), b"\x1b[?7u".to_vec());
    // pop N: stack was [2] from the push above, >0 pushes another 0
    feed(&mut s, "\x1b[=0u\x1b[>0u");
    assert_eq!(s.kitty_flags(), 0);
    feed(&mut s, "\x1b[<1u");
    assert_eq!(s.kitty_flags(), 0);
    feed(&mut s, "\x1b[<1u");
    assert_eq!(s.kitty_flags(), 2, "second pop restores the earlier value");
    // RIS resets flags and stack.
    feed(&mut s, "\x1b[>4u\x1bc");
    assert_eq!(s.kitty_flags(), 0);
    feed(&mut s, "\x1b[<u");
    assert_eq!(s.kitty_flags(), 0);
    // push 0 is a real push; pop restores prior value
    feed(&mut s, "\x1b[>6u\x1b[>0u");
    assert_eq!(s.kitty_flags(), 0);
    feed(&mut s, "\x1b[<u");
    assert_eq!(s.kitty_flags(), 6);
}

#[test]
fn osc8_hyperlinks_attach_to_cells_and_close() {
    let mut s = Screen::new(40, 3);
    feed(
        &mut s,
        "\x1b]8;id=42;https://example.com/a\x07click\x1b]8;;\x07 plain",
    );
    for c in 0..5 {
        assert_eq!(s.hyperlink_at(0, c), Some("https://example.com/a"));
    }
    assert_eq!(s.hyperlink_at(0, 5), None);
    assert_eq!(s.hyperlink_at(0, 6), None);
    assert_eq!(s.hyperlink_at(1, 0), None);
    assert_eq!(s.hyperlink_at(99, 0), None);
    // ST terminator and different URI
    feed(&mut s, "\x1b]8;;https://two.test/\x1b\\XY\x1b]8;;\x07");
    assert_eq!(s.hyperlink_at(0, 11), Some("https://two.test/"));
    assert_eq!(s.hyperlink_at(0, 12), Some("https://two.test/"));
    assert_eq!(s.hyperlink_at(0, 13), None);
    // Split across feeds.
    feed(&mut s, "\x1b]8;;http://split");
    feed(&mut s, ".test\x07Z\x1b]8;");
    feed(&mut s, ";\x07Q");
    assert_eq!(s.hyperlink_at(0, 13), Some("http://split.test"));
    assert_eq!(s.hyperlink_at(0, 14), None);
    // OSC 52 is ignored (no clipboard access, no response).
    let _ = s.take_responses();
    feed(&mut s, "\x1b]52;c;YWJj\x07");
    assert!(s.take_responses().is_empty());
    assert_eq!(s.cell_at(0, 14).ch, 'Q');
}

#[test]
fn osc8_links_move_with_text_and_clear_on_erase() {
    let mut s = Screen::new(10, 2);
    feed(&mut s, "AB\r\n");
    feed(&mut s, "\x1b]8;;https://x.test\x07CD\x1b]8;;\x07");
    assert_eq!(s.hyperlink_at(1, 0), Some("https://x.test"));
    // newline on the last row scrolls: the link travels with the text
    feed(&mut s, "\r\n");
    assert_eq!(s.hyperlink_at(0, 0), Some("https://x.test"));
    assert_eq!(s.hyperlink_at(0, 1), Some("https://x.test"));
    assert_eq!(s.hyperlink_at(1, 0), None);
    // erase display clears links
    feed(&mut s, "\x1b[2J");
    assert_eq!(s.hyperlink_at(0, 0), None);
    // writing over a cell without an open link clears its link
    feed(&mut s, "\x1b[1;1H\x1b]8;;https://y.test\x07ZZ\x1b]8;;\x07\x1b[1;2Hq");
    assert_eq!(s.hyperlink_at(0, 0), Some("https://y.test"));
    assert_eq!(s.hyperlink_at(0, 1), None);
    // RIS clears links
    feed(&mut s, "\x1bc");
    assert_eq!(s.hyperlink_at(0, 0), None);
}

// ---------------------------------------------------------------------------
// S5: Screen::hyperlink_spans() — merged runs of OSC 8 links on the screen
// ---------------------------------------------------------------------------

use tadd_vt::HyperlinkSpan;

fn span(row: usize, col: usize, len: usize, uri: &str) -> HyperlinkSpan {
    HyperlinkSpan { row, col, len, uri: uri.to_string() }
}

#[test]
fn hyperlink_spans_merges_runs_and_two_links_in_one_row() {
    let mut s = Screen::new(40, 4);
    // Row 0: link A (2 cells), link B (3 cells), plain text.
    feed(
        &mut s,
        "\x1b]8;;https://a.test/one\x07AA\x1b]8;;https://b.test/two\x07BBB\x1b]8;;\x07xx\r\n",
    );
    // Row 1: the same URI opened twice back-to-back still merges into one span
    // (same link id, adjacent cells), then a different URI separated by a gap.
    feed(
        &mut s,
        "\x1b]8;;https://a.test/one\x07C\x1b]8;;\x07\x1b]8;;https://a.test/one\x07D\x1b]8;;\x07 \
         \x1b]8;;https://c.test/three\x07EF\x1b]8;;\x07\r\n",
    );
    // Row 2: plain text before and after a link, so col != 0.
    feed(&mut s, "  \x1b]8;;https://d.test/four\x07GG\x1b]8;;\x07  \r\n");

    let spans = s.hyperlink_spans();
    assert_eq!(
        spans,
        vec![
            span(0, 0, 2, "https://a.test/one"),
            span(0, 2, 3, "https://b.test/two"),
            span(1, 0, 2, "https://a.test/one"),
            span(1, 3, 2, "https://c.test/three"),
            span(2, 2, 2, "https://d.test/four"),
        ],
        "unexpected spans: {spans:?}"
    );
}

#[test]
fn hyperlink_spans_shift_with_scrollback() {
    let mut s = Screen::new(10, 2);
    feed(&mut s, "AB\r\n");
    feed(&mut s, "\x1b]8;;https://x.test\x07CD\x1b]8;;\x07");
    assert_eq!(s.hyperlink_spans(), vec![span(1, 0, 2, "https://x.test")]);
    // Newline on the last row scrolls the screen: the span moves up with text.
    feed(&mut s, "\r\n");
    assert_eq!(s.hyperlink_spans(), vec![span(0, 0, 2, "https://x.test")]);
    // Another scroll pushes it off the visible screen entirely.
    feed(&mut s, "\r\n");
    assert!(s.hyperlink_spans().is_empty(), "spans: {:?}", s.hyperlink_spans());
}

#[test]
fn hyperlink_spans_close_erase_and_overwrite() {
    let mut s = Screen::new(20, 3);
    feed(&mut s, "\x1b]8;;https://k.test\x07LINK\x1b]8;;\x07 plain");
    assert_eq!(s.hyperlink_spans(), vec![span(0, 0, 4, "https://k.test")]);

    // OSC 8;; (empty URI) closes the link: following cells are not linked.
    feed(&mut s, " more\x1b]8;;https://k.test\x07T\x1b]8;;\x07");
    let spans = s.hyperlink_spans();
    assert_eq!(spans.len(), 2, "spans: {spans:?}");
    assert_eq!(spans[0], span(0, 0, 4, "https://k.test"));
    // "LINK plain more" is 15 cells; T is at col 15.
    assert_eq!(spans[1], span(0, 15, 1, "https://k.test"), "spans: {spans:?}");

    // Writing a plain character over a linked cell splits the run.
    feed(&mut s, "\x1b[1;2Hx");
    let spans = s.hyperlink_spans();
    assert_eq!(
        spans,
        vec![
            span(0, 0, 1, "https://k.test"),
            span(0, 2, 2, "https://k.test"),
            span(0, 15, 1, "https://k.test"),
        ],
        "spans: {spans:?}"
    );

    // Erasing the display drops all link cells.
    feed(&mut s, "\x1b[2J");
    assert!(s.hyperlink_spans().is_empty(), "spans: {:?}", s.hyperlink_spans());
}

// ---------------------------------------------------------------------------
// S4: replay corpus (crates/tadd-vt/tests/corpus/*.vt + *.expected)
// ---------------------------------------------------------------------------

fn corpus_dump(s: &Screen) -> String {
    let mut out = String::new();
    out.push_str("== text ==\n");
    out.push_str(&s.text());
    out.push_str("\n== attrs ==\n");
    for r in 0..s.rows() {
        let mut run: Option<(u16, usize)> = None;
        for c in 0..=s.cols() {
            let a = if c < s.cols() { s.cell_at(r, c).attrs } else { 0xdead };
            match run {
                None => {
                    if c < s.cols() && a != 0 {
                        run = Some((a, c));
                    }
                }
                Some((ra, start)) => {
                    if a != ra {
                        if ra != 0 {
                            out.push_str(&format!("{r}:{start}-{c}={ra:04x}\n"));
                        }
                        run = if c < s.cols() && a != 0 { Some((a, c)) } else { None };
                    }
                }
            }
        }
    }
    out.push_str("== links ==\n");
    for r in 0..s.rows() {
        let mut c = 0;
        while c < s.cols() {
            if let Some(uri) = s.hyperlink_at(r, c) {
                let start = c;
                while c < s.cols() && s.hyperlink_at(r, c) == Some(uri) {
                    c += 1;
                }
                out.push_str(&format!("{r}:{start}-{c}={uri}\n"));
            } else {
                c += 1;
            }
        }
    }
    let (cr, cc) = s.cursor();
    out.push_str(&format!(
        "== state ==\ncursor={cr},{cc}\ncursor_shape={}\nkitty_flags={}\ntitle={}\n",
        s.cursor_shape(),
        s.kitty_flags(),
        s.title()
    ));
    out
}

#[test]
fn replay_corpus_matches_expected_and_byte_splits() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("corpus");
    let mut names: Vec<String> = std::fs::read_dir(&dir)
        .expect("corpus dir")
        .filter_map(|e| e.ok())
        .filter_map(|e| {
            let n = e.file_name().to_string_lossy().into_owned();
            if n.ends_with(".vt") {
                Some(n)
            } else {
                None
            }
        })
        .collect();
    names.sort();
    assert!(!names.is_empty(), "no .vt files in {}", dir.display());
    let bless = std::env::var("TADD_BLESS").as_deref() == Ok("1");
    for name in &names {
        let raw = std::fs::read(dir.join(name)).unwrap();
        // Optional header line `# size WxH` (default 80x24).
        let (cols, rows, body): (usize, usize, &[u8]) = if raw.starts_with(b"# size ")
            && !raw.starts_with(b"# size 80x24")
        {
            let nl = raw.iter().position(|&b| b == b'\n').unwrap();
            let hdr = std::str::from_utf8(&raw[..nl]).unwrap();
            let dims = hdr.trim_start_matches("# size ").trim();
            let (w, h) = dims.split_once('x').expect("WxH");
            (
                w.parse().unwrap(),
                h.parse().unwrap(),
                &raw[nl + 1 + usize::from(raw.get(nl + 1) == Some(&b'\n'))..],
            )
        } else {
            (80, 24, &raw[..])
        };
        let mut s = Screen::new(cols, rows);
        s.feed(body);
        let whole = corpus_dump(&s);
        // The same bytes fed one at a time must produce the same screen.
        let mut split = Screen::new(cols, rows);
        for &b in body {
            split.feed(&[b]);
        }
        let split_dump = corpus_dump(&split);
        assert_eq!(whole, split_dump, "byte-split mismatch in {name}");
        let exp_path = dir.join(name.replace(".vt", ".expected"));
        if bless {
            std::fs::write(&exp_path, &whole).unwrap();
            continue;
        }
        let expected = std::fs::read_to_string(&exp_path)
            .unwrap_or_else(|e| panic!("missing {}: {e}", exp_path.display()));
        assert_eq!(whole, expected, "replay mismatch in {name}");
    }
}
