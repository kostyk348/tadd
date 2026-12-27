//! Keyboard encoding: winit logical key + text + modifiers -> PTY bytes.

use crate::layout::Dir;
use winit::keyboard::{Key, NamedKey};

/// tmux-style prefix commands (the key pressed after Ctrl+B).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PrefixCmd {
    SplitRight,
    SplitDown,
    Close,
    Focus(Dir),
    NextFocus,
    Present,
    Center,
    FitAll,
    Zoom100,
    ZoomStep,
    Help,
    /// S2: `[` — copy/scroll view of the focused pane.
    ScrollView,
    /// S2: `/` — search overlay over pane outputs.
    Search,
    /// S2: `s` — toggle broadcast for the focused pane's cluster.
    Sync,
    /// S2: `b` — bookmark the current camera (`bN`).
    BookmarkAdd,
    /// S2: `B` — jump to the next bookmark in cycle.
    BookmarkNext,
    /// S2: `u` — undelete the last closed pane.
    Undelete,
    /// S3: `g` — command blocks journal overlay.
    Blocks,
    Cancel,
}

/// Is this key press the canvas prefix (Ctrl+B)? It is consumed and never
/// sent to the PTY.
pub fn is_prefix_key(logical: &Key, ctrl: bool) -> bool {
    match logical {
        Key::Character(s) => ctrl && s.eq_ignore_ascii_case("b"),
        _ => false,
    }
}

/// Map the key pressed while `prefix_pending` to a canvas command.
pub fn prefix_command(logical: &Key) -> Option<PrefixCmd> {
    match logical {
        Key::Named(NamedKey::Tab) => Some(PrefixCmd::NextFocus),
        Key::Named(NamedKey::Escape) => Some(PrefixCmd::Cancel),
        Key::Named(NamedKey::ArrowLeft) => Some(PrefixCmd::Focus(Dir::Left)),
        Key::Named(NamedKey::ArrowRight) => Some(PrefixCmd::Focus(Dir::Right)),
        Key::Named(NamedKey::ArrowUp) => Some(PrefixCmd::Focus(Dir::Up)),
        Key::Named(NamedKey::ArrowDown) => Some(PrefixCmd::Focus(Dir::Down)),
        Key::Named(NamedKey::Space) => Some(PrefixCmd::ZoomStep),
        Key::Character(s) => {
            let mut ch = s.chars();
            let c = ch.next()?;
            if ch.next().is_some() {
                // Multi-char text (IME/paste) is not a prefix command.
                return None;
            }
            // Case-sensitive commands first (`B` cycles bookmarks, `b` adds).
            match c {
                'B' => return Some(PrefixCmd::BookmarkNext),
                'b' => return Some(PrefixCmd::BookmarkAdd),
                _ => {}
            }
            match c.to_ascii_lowercase() {
                'n' | '|' => Some(PrefixCmd::SplitRight),
                'd' | '-' => Some(PrefixCmd::SplitDown),
                'x' => Some(PrefixCmd::Close),
                'h' => Some(PrefixCmd::Focus(Dir::Left)),
                'j' => Some(PrefixCmd::Focus(Dir::Down)),
                'k' => Some(PrefixCmd::Focus(Dir::Up)),
                'l' => Some(PrefixCmd::Focus(Dir::Right)),
                'o' => Some(PrefixCmd::NextFocus),
                'z' => Some(PrefixCmd::Present),
                'c' => Some(PrefixCmd::Center),
                'm' => Some(PrefixCmd::FitAll),
                '0' => Some(PrefixCmd::Zoom100),
                ' ' => Some(PrefixCmd::ZoomStep),
                '[' => Some(PrefixCmd::ScrollView),
                '/' => Some(PrefixCmd::Search),
                's' => Some(PrefixCmd::Sync),
                'u' => Some(PrefixCmd::Undelete),
                'g' => Some(PrefixCmd::Blocks),
                '?' => Some(PrefixCmd::Help),
                _ => None,
            }
        }
        _ => None,
    }
}

/// Encode a key press into the bytes that should be written to the PTY.
///
/// * Named keys: Enter `\r`, Backspace `0x7f`, Tab `\t`, Escape `0x1b`,
///   arrows CSI (`\x1b[A..D`) or SS3 (`\x1bOA..D`) in application cursor mode,
///   Home/End, PageUp/PageDown, Insert/Delete.
/// * `Character`: with Ctrl — a control byte (`a-z` -> `0x01..0x1a`, `[ \ ] ^ _ @`,
///   Cyrillic letters mapped by alphabet index); otherwise `text` as UTF-8.
/// * Alt prefixes the Character result with `0x1b`.
/// * Returns `None` when the key produces nothing (modifier-only keys, or a
///   Character with `text == None` and no Ctrl mapping).
pub fn encode_key(
    logical: &Key,
    text: Option<&str>,
    ctrl: bool,
    alt: bool,
    app_cursor: bool,
) -> Option<Vec<u8>> {
    match logical {
        Key::Named(named) => {
            let seq: &[u8] = match named {
                NamedKey::Enter => b"\r",
                NamedKey::Backspace => b"\x7f",
                NamedKey::Tab => b"\t",
                NamedKey::Escape => b"\x1b",
                NamedKey::ArrowUp => {
                    if app_cursor {
                        b"\x1bOA"
                    } else {
                        b"\x1b[A"
                    }
                }
                NamedKey::ArrowDown => {
                    if app_cursor {
                        b"\x1bOB"
                    } else {
                        b"\x1b[B"
                    }
                }
                NamedKey::ArrowRight => {
                    if app_cursor {
                        b"\x1bOC"
                    } else {
                        b"\x1b[C"
                    }
                }
                NamedKey::ArrowLeft => {
                    if app_cursor {
                        b"\x1bOD"
                    } else {
                        b"\x1b[D"
                    }
                }
                NamedKey::Home => b"\x1b[H",
                NamedKey::End => b"\x1b[F",
                NamedKey::PageUp => b"\x1b[5~",
                NamedKey::PageDown => b"\x1b[6~",
                NamedKey::Insert => b"\x1b[2~",
                NamedKey::Delete => b"\x1b[3~",
                NamedKey::Space => b" ",
                _ => return None,
            };
            let mut out = seq.to_vec();
            if alt {
                out.insert(0, 0x1b);
            }
            Some(out)
        }
        Key::Character(s) => {
            let mut out = if ctrl {
                match ctrl_byte(s) {
                    Some(b) => vec![b],
                    None => {
                        // winit may already deliver the control byte as `text`
                        // (e.g. text == "\u{1}"); never append it twice.
                        let t = text?;
                        let mut it = t.chars();
                        let c = it.next()?;
                        if it.next().is_some() {
                            return None;
                        }
                        let u = c as u32;
                        if u < 0x20 || u == 0x7f {
                            vec![c as u8]
                        } else {
                            return None;
                        }
                    }
                }
            } else {
                let t = text?;
                if t.is_empty() {
                    return None;
                }
                t.as_bytes().to_vec()
            };
            if alt {
                out.insert(0, 0x1b);
            }
            Some(out)
        }
        _ => {
            let t = text?;
            if t.is_empty() {
                return None;
            }
            let mut out = t.as_bytes().to_vec();
            if alt {
                out.insert(0, 0x1b);
            }
            Some(out)
        }
    }
}

/// Kitty keyboard protocol flags (subset we understand).
pub const KITTY_DISAMBIGUATE: u16 = 1 << 0;
pub const KITTY_REPORT_EVENTS: u16 = 1 << 1;
pub const KITTY_ALTERNATE_KEYS: u16 = 1 << 2;
pub const KITTY_ALL_KEYS: u16 = 1 << 3;

/// Kitty functional key codes (beyond the legacy codepoint keys).
fn kitty_named_code(named: &NamedKey) -> Option<u32> {
    Some(match named {
        NamedKey::Escape => 27,
        NamedKey::Enter => 13,
        NamedKey::Tab => 9,
        NamedKey::Backspace => 127,
        NamedKey::Space => 32,
        NamedKey::Insert => 57348,
        NamedKey::Delete => 57349,
        NamedKey::ArrowLeft => 57350,
        NamedKey::ArrowRight => 57351,
        NamedKey::ArrowUp => 57352,
        NamedKey::ArrowDown => 57353,
        NamedKey::PageUp => 57354,
        NamedKey::PageDown => 57355,
        NamedKey::Home => 57356,
        NamedKey::End => 57357,
        NamedKey::F1 => 57364,
        NamedKey::F2 => 57365,
        NamedKey::F3 => 57366,
        NamedKey::F4 => 57367,
        NamedKey::F5 => 57368,
        NamedKey::F6 => 57369,
        NamedKey::F7 => 57370,
        NamedKey::F8 => 57371,
        NamedKey::F9 => 57372,
        NamedKey::F10 => 57373,
        NamedKey::F11 => 57374,
        NamedKey::F12 => 57375,
        _ => return None,
    })
}

fn csi_u(code: u32, mods: u32, ev: Option<u32>) -> Vec<u8> {
    csi_u_fields(&code.to_string(), mods, ev)
}

/// Kitty alternate-key form: `CSI unicode-key:shifted-key ; mods:ev u`.
fn csi_u_alt(base: u32, shifted: u32, mods: u32, ev: Option<u32>) -> Vec<u8> {
    csi_u_fields(&format!("{base}:{shifted}"), mods, ev)
}

fn csi_u_fields(code: &str, mods: u32, ev: Option<u32>) -> Vec<u8> {
    // Kitty: modifiers field omitted when 1; event type appended as `:ev`.
    let mut s = format!("\x1b[{code}");
    if mods != 1 || ev.is_some() {
        s.push(';');
        s.push_str(&mods.to_string());
        if let Some(e) = ev {
            s.push(':');
            s.push_str(&e.to_string());
        }
    }
    s.push('u');
    s.into_bytes()
}

fn legacy_arrow(final_ch: u8, mods: u32, ev: Option<u32>) -> Vec<u8> {
    let mut s = String::from("\x1b[");
    if mods == 1 && ev.is_none() {
        s.push(final_ch as char);
    } else {
        s.push_str("1;");
        s.push_str(&mods.to_string());
        if let Some(e) = ev {
            s.push(':');
            s.push_str(&e.to_string());
        }
        s.push(final_ch as char);
    }
    s.into_bytes()
}

fn legacy_tilde(code: u32, mods: u32, ev: Option<u32>) -> Vec<u8> {
    let mut s = format!("\x1b[{}", code);
    if mods != 1 || ev.is_some() {
        s.push(';');
        s.push_str(&mods.to_string());
        if let Some(e) = ev {
            s.push(':');
            s.push_str(&e.to_string());
        }
    }
    s.push('~');
    s.into_bytes()
}

fn legacy_fkey(which: u32, mods: u32, ev: Option<u32>) -> Vec<u8> {
    // F1..F4: SS3 when plain, CSI 1;mods P..S when modified.
    // F5..F12: `CSI <code> ~`.
    if which <= 4 {
        let letter = b'P' + (which - 1) as u8;
        if mods == 1 && ev.is_none() {
            return vec![0x1b, b'O', letter];
        }
        return legacy_arrow(letter, mods, ev);
    }
    let code = match which {
        5 => 15,
        6 => 17,
        7 => 18,
        8 => 19,
        9 => 20,
        10 => 21,
        11 => 23,
        12 => 24,
        _ => 24,
    };
    legacy_tilde(code, mods, ev)
}

/// Encode a key event honouring the kitty keyboard protocol.
///
/// `kitty_flags == 0` falls back to the legacy [`encode_key`] byte encoding.
/// With flags set:
/// * bit0 (`disambiguate`): Esc/Enter/Tab/Backspace and modified keys as
///   `CSI code ; mods u` (`mods = 1 + shift + 2*alt + 4*ctrl`, omitted when 1);
///   arrows/nav/F-keys keep legacy forms with modifiers;
/// * bit1 (`report events`): press/repeat/release, event type encoded as
///   `;mods:ev` (1 press, 2 repeat, 3 release);
/// * bit3 (`all keys as escape codes`): every key as `CSI code ; mods u`.
#[allow(clippy::too_many_arguments)]
pub fn encode_key_ex(
    logical: &Key,
    text: Option<&str>,
    ctrl: bool,
    alt: bool,
    shift: bool,
    app_cursor: bool,
    kitty_flags: u16,
    event_type: u8,
) -> Option<Vec<u8>> {
    if kitty_flags == 0 {
        if event_type != 1 {
            return None;
        }
        return encode_key(logical, text, ctrl, alt, app_cursor);
    }
    let dis = kitty_flags & KITTY_DISAMBIGUATE != 0;
    let all = kitty_flags & KITTY_ALL_KEYS != 0;
    let events = kitty_flags & KITTY_REPORT_EVENTS != 0;
    let alt_keys = kitty_flags & KITTY_ALTERNATE_KEYS != 0;
    if event_type != 1 && !events {
        return None;
    }
    let mods = 1 + shift as u32 + 2 * alt as u32 + 4 * ctrl as u32;
    let ev = if events {
        match event_type {
            2 => Some(2u32),
            3 => Some(3u32),
            _ => None,
        }
    } else {
        None
    };

    match logical {
        Key::Named(named) => {
            let code = kitty_named_code(named)?;
            let arrows = matches!(
                named,
                NamedKey::ArrowUp
                    | NamedKey::ArrowDown
                    | NamedKey::ArrowLeft
                    | NamedKey::ArrowRight
            );
            let nav = matches!(
                named,
                NamedKey::Home
                    | NamedKey::End
                    | NamedKey::PageUp
                    | NamedKey::PageDown
                    | NamedKey::Insert
                    | NamedKey::Delete
            );
            let fkey = match named {
                NamedKey::F1 => Some(1u32),
                NamedKey::F2 => Some(2),
                NamedKey::F3 => Some(3),
                NamedKey::F4 => Some(4),
                NamedKey::F5 => Some(5),
                NamedKey::F6 => Some(6),
                NamedKey::F7 => Some(7),
                NamedKey::F8 => Some(8),
                NamedKey::F9 => Some(9),
                NamedKey::F10 => Some(10),
                NamedKey::F11 => Some(11),
                NamedKey::F12 => Some(12),
                _ => None,
            };
            if let Some(which) = fkey {
                if all {
                    return Some(csi_u(code, mods, ev));
                }
                return Some(legacy_fkey(which, mods, ev));
            }
            if arrows || nav {
                if all {
                    return Some(csi_u(code, mods, ev));
                }
                if mods == 1 && ev.is_none() {
                    return encode_key(logical, None, false, false, app_cursor);
                }
                return Some(match named {
                    NamedKey::ArrowUp => legacy_arrow(b'A', mods, ev),
                    NamedKey::ArrowDown => legacy_arrow(b'B', mods, ev),
                    NamedKey::ArrowRight => legacy_arrow(b'C', mods, ev),
                    NamedKey::ArrowLeft => legacy_arrow(b'D', mods, ev),
                    NamedKey::Home => legacy_arrow(b'H', mods, ev),
                    NamedKey::End => legacy_arrow(b'F', mods, ev),
                    NamedKey::PageUp => legacy_tilde(5, mods, ev),
                    NamedKey::PageDown => legacy_tilde(6, mods, ev),
                    NamedKey::Insert => legacy_tilde(2, mods, ev),
                    NamedKey::Delete => legacy_tilde(3, mods, ev),
                    _ => unreachable!(),
                });
            }
            // Esc / Enter / Tab / Backspace / Space.
            let is_disambig_special = matches!(
                named,
                NamedKey::Escape | NamedKey::Enter | NamedKey::Tab | NamedKey::Backspace
            );
            let need_csi = all
                || ev.is_some()
                || event_type != 1
                || (dis && (is_disambig_special || mods != 1));
            if need_csi {
                return Some(csi_u(code, mods, ev));
            }
            if named == &NamedKey::Space {
                if let Some(t) = text {
                    if !t.is_empty() {
                        return Some(t.as_bytes().to_vec());
                    }
                }
                return Some(b" ".to_vec());
            }
            encode_key(logical, None, false, false, app_cursor)
        }
        Key::Character(s) => {
            // Multi-char text (IME/paste) is never a single key event.
            if s.chars().count() != 1 || text.map(|t| t.chars().count() > 1).unwrap_or(false) {
                if event_type != 1 {
                    return None;
                }
                return encode_key(logical, text, ctrl, alt, app_cursor);
            }
            let code = s.chars().next()? as u32;
            // Shift alone on a printable key still yields text: keep legacy UTF-8
            // bytes (winit gives us the shifted codepoint, not the base-layout
            // key kitty expects in `CSI code;2u`). Ctrl/Alt and explicit
            // all-keys/report-events modes use CSI u. With bit2 (report
            // With bit2 (report alternate keys) Shift on an ASCII letter
            // reports the base key and the shifted key per kitty:
            // `CSI base:shifted ; mods u` (e.g. Shift+a -> CSI 97:65;2u).
            // Shifted punctuation has an unknown base-layout key from winit,
            // so it stays on the legacy text path (fish-compatible).
            let ctrl_or_alt = ctrl || alt;
            let alt_base = if alt_keys && shift {
                let ch = s.chars().next()?;
                if ch.is_ascii_uppercase() {
                    Some(ch.to_ascii_lowercase() as u32)
                } else {
                    None
                }
            } else {
                None
            };
            let need_csi = all
                || ev.is_some()
                || event_type != 1
                || (dis && ctrl_or_alt)
                || alt_base.is_some()
                || (alt_keys && alt && !shift);
            if need_csi {
                if let Some(base) = alt_base {
                    return Some(csi_u_alt(base, code, mods, ev));
                }
                return Some(csi_u(code, mods, ev));
            }
            encode_key(logical, text, false, false, app_cursor)
        }
        _ => {
            if event_type != 1 {
                return None;
            }
            encode_key(logical, text, ctrl, alt, app_cursor)
        }
    }
}

fn ctrl_byte(s: &str) -> Option<u8> {
    let mut it = s.chars();
    let ch = it.next()?;
    if it.next().is_some() {
        return None;
    }
    match ch {
        'a'..='z' => Some((ch as u8) - b'a' + 1),
        'A'..='Z' => Some((ch as u8) - b'A' + 1),
        '[' => Some(0x1b),
        '\\' => Some(0x1c),
        ']' => Some(0x1d),
        '^' => Some(0x1e),
        '_' => Some(0x1f),
        '@' | ' ' => Some(0x00),
        '?' => Some(0x7f),
        // Cyrillic letters: alphabet index mapped into 0x01..=0x1a.
        'а'..='я' | 'А'..='Я' => {
            let base = if ch.is_uppercase() { 'А' as u32 } else { 'а' as u32 };
            Some((((ch as u32 - base) % 26) + 1) as u8)
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use winit::keyboard::Key;

    fn chr(s: &str) -> Key {
        Key::Character(s.into())
    }
    fn named(n: NamedKey) -> Key {
        Key::Named(n)
    }

    #[test]
    fn named_keys_basic() {
        let e = |n| encode_key(&named(n), Some("x"), false, false, false).unwrap();
        assert_eq!(e(NamedKey::Enter), b"\r");
        assert_eq!(e(NamedKey::Backspace), vec![0x7f]);
        assert_eq!(e(NamedKey::Tab), b"\t");
        assert_eq!(e(NamedKey::Escape), vec![0x1b]);
        assert_eq!(e(NamedKey::Home), b"\x1b[H");
        assert_eq!(e(NamedKey::End), b"\x1b[F");
        assert_eq!(e(NamedKey::PageUp), b"\x1b[5~");
        assert_eq!(e(NamedKey::PageDown), b"\x1b[6~");
        assert_eq!(e(NamedKey::Insert), b"\x1b[2~");
        assert_eq!(e(NamedKey::Delete), b"\x1b[3~");
    }

    #[test]
    fn arrows_normal_and_app_cursor() {
        let arrows = [
            (NamedKey::ArrowUp, b"\x1b[A".as_slice(), b"\x1bOA".as_slice()),
            (NamedKey::ArrowDown, b"\x1b[B", b"\x1bOB"),
            (NamedKey::ArrowRight, b"\x1b[C", b"\x1bOC"),
            (NamedKey::ArrowLeft, b"\x1b[D", b"\x1bOD"),
        ];
        for (n, normal, app) in arrows {
            assert_eq!(encode_key(&named(n), None, false, false, false).unwrap(), normal);
            assert_eq!(encode_key(&named(n), None, false, false, true).unwrap(), app);
        }
    }

    #[test]
    fn plain_text_and_cyrillic() {
        assert_eq!(encode_key(&chr("a"), Some("a"), false, false, false).unwrap(), b"a");
        assert_eq!(encode_key(&chr("ж"), Some("ж"), false, false, false).unwrap(), "ж".as_bytes());
        assert_eq!(encode_key(&chr("П"), Some("П"), false, false, false).unwrap(), "П".as_bytes());
        assert_eq!(encode_key(&chr("я"), Some("я"), false, false, false).unwrap(), "я".as_bytes());
        // Multi-byte text passes through as UTF-8.
        assert_eq!(encode_key(&chr("€"), Some("€"), false, false, false).unwrap(), "€".as_bytes());
    }

    #[test]
    fn named_space_and_unknown_named_with_text() {
        // X11/XKB delivers Space as Key::Named(Space) with text " ".
        assert_eq!(encode_key(&named(NamedKey::Space), Some(" "), false, false, false).unwrap(), b" ");
        assert_eq!(encode_key(&named(NamedKey::Space), None, false, false, false).unwrap(), b" ");
        // Any other named key that carries printable text must not be dropped.
        assert_eq!(
            encode_key(&named(NamedKey::Space), Some(" "), false, true, false).unwrap(),
            b"\x1b "
        );
    }

    #[test]
    fn ctrl_letters_and_punctuation() {
        assert_eq!(encode_key(&chr("a"), Some("a"), true, false, false).unwrap(), vec![0x01]);
        assert_eq!(encode_key(&chr("c"), Some("c"), true, false, false).unwrap(), vec![0x03]);
        assert_eq!(encode_key(&chr("z"), Some("z"), true, false, false).unwrap(), vec![0x1a]);
        assert_eq!(encode_key(&chr("C"), Some("C"), true, false, false).unwrap(), vec![0x03]);
        assert_eq!(encode_key(&chr("["), Some("["), true, false, false).unwrap(), vec![0x1b]);
        assert_eq!(encode_key(&chr("\\"), Some("\\"), true, false, false).unwrap(), vec![0x1c]);
        assert_eq!(encode_key(&chr("]"), Some("]"), true, false, false).unwrap(), vec![0x1d]);
        assert_eq!(encode_key(&chr("^"), Some("^"), true, false, false).unwrap(), vec![0x1e]);
        assert_eq!(encode_key(&chr("_"), Some("_"), true, false, false).unwrap(), vec![0x1f]);
        assert_eq!(encode_key(&chr(" "), Some(" "), true, false, false).unwrap(), vec![0x00]);
    }

    #[test]
    fn ctrl_without_text_and_winit_control_text() {
        // Ctrl+a with text None: still mapped from the logical key.
        assert_eq!(encode_key(&chr("a"), None, true, false, false).unwrap(), vec![0x01]);
        // winit sometimes gives text == "\u{1}" for Ctrl+a — no duplication.
        assert_eq!(encode_key(&chr("a"), Some("\u{1}"), true, false, false).unwrap(), vec![0x01]);
        // Unmapped logical key with a pre-made control char in text.
        assert_eq!(encode_key(&chr("1"), Some("\u{1}"), true, false, false).unwrap(), vec![0x01]);
        // Ctrl+ё has no mapping and text isn't a control char -> None.
        assert_eq!(encode_key(&chr("ё"), Some("ё"), true, false, false), None);
    }

    #[test]
    fn ctrl_cyrillic_maps_by_index() {
        assert_eq!(encode_key(&chr("а"), Some("а"), true, false, false).unwrap(), vec![0x01]);
        assert_eq!(encode_key(&chr("с"), Some("с"), true, false, false).unwrap(), vec![0x12]);
        assert_eq!(encode_key(&chr("А"), None, true, false, false).unwrap(), vec![0x01]);
    }

    #[test]
    fn alt_prefix() {
        assert_eq!(encode_key(&chr("b"), Some("b"), false, true, false).unwrap(), b"\x1bb");
        assert_eq!(encode_key(&chr("x"), Some("x"), true, true, false).unwrap(), vec![0x1b, 0x18]);
        assert_eq!(encode_key(&chr("б"), Some("б"), false, true, false).unwrap(), {
            let mut v = vec![0x1b];
            v.extend_from_slice("б".as_bytes());
            v
        });
    }

    #[test]
    fn prefix_key_and_commands() {
        assert!(is_prefix_key(&chr("b"), true));
        assert!(is_prefix_key(&chr("B"), true));
        assert!(!is_prefix_key(&chr("b"), false));
        assert!(!is_prefix_key(&named(NamedKey::Escape), true));
        let cmd = |k: Key| prefix_command(&k).unwrap();
        assert_eq!(cmd(chr("n")), PrefixCmd::SplitRight);
        assert_eq!(cmd(chr("|")), PrefixCmd::SplitRight);
        assert_eq!(cmd(chr("d")), PrefixCmd::SplitDown);
        assert_eq!(cmd(chr("-")), PrefixCmd::SplitDown);
        assert_eq!(cmd(chr("x")), PrefixCmd::Close);
        assert_eq!(cmd(chr("h")), PrefixCmd::Focus(Dir::Left));
        assert_eq!(cmd(chr("j")), PrefixCmd::Focus(Dir::Down));
        assert_eq!(cmd(chr("k")), PrefixCmd::Focus(Dir::Up));
        assert_eq!(cmd(chr("l")), PrefixCmd::Focus(Dir::Right));
        assert_eq!(cmd(chr("o")), PrefixCmd::NextFocus);
        assert_eq!(cmd(named(NamedKey::Tab)), PrefixCmd::NextFocus);
        assert_eq!(cmd(chr("z")), PrefixCmd::Present);
        assert_eq!(cmd(chr("c")), PrefixCmd::Center);
        assert_eq!(cmd(chr("m")), PrefixCmd::FitAll);
        assert_eq!(cmd(chr("0")), PrefixCmd::Zoom100);
        assert_eq!(cmd(chr(" ")), PrefixCmd::ZoomStep);
        assert_eq!(cmd(chr("?")), PrefixCmd::Help);
        assert_eq!(cmd(chr("[")), PrefixCmd::ScrollView);
        assert_eq!(cmd(chr("/")), PrefixCmd::Search);
        assert_eq!(cmd(chr("s")), PrefixCmd::Sync);
        assert_eq!(cmd(chr("b")), PrefixCmd::BookmarkAdd);
        assert_eq!(cmd(chr("B")), PrefixCmd::BookmarkNext);
        assert_eq!(cmd(chr("u")), PrefixCmd::Undelete);
        assert_eq!(cmd(chr("g")), PrefixCmd::Blocks);
        assert_eq!(cmd(named(NamedKey::Escape)), PrefixCmd::Cancel);
        assert_eq!(cmd(named(NamedKey::ArrowLeft)), PrefixCmd::Focus(Dir::Left));
        assert_eq!(cmd(named(NamedKey::ArrowDown)), PrefixCmd::Focus(Dir::Down));
        assert_eq!(prefix_command(&chr("q")), None);
        assert_eq!(prefix_command(&chr("ab")), None);
    }

    #[test]
    fn kitty_disambiguate_encodes_specials_and_modified_keys() {
        let f = KITTY_DISAMBIGUATE;
        // With disambiguate, Esc/Enter/Tab/Backspace become CSI u (mods omitted when 1).
        assert_eq!(encode_key_ex(&named(NamedKey::Escape), None, false, false, false, false, f, 1).unwrap(), b"\x1b[27u");
        assert_eq!(encode_key_ex(&named(NamedKey::Enter), None, false, false, false, false, f, 1).unwrap(), b"\x1b[13u");
        assert_eq!(encode_key_ex(&named(NamedKey::Tab), None, false, false, false, false, f, 1).unwrap(), b"\x1b[9u");
        assert_eq!(encode_key_ex(&named(NamedKey::Backspace), None, false, false, false, false, f, 1).unwrap(), b"\x1b[127u");
        // Plain printable keys stay legacy bytes.
        assert_eq!(encode_key_ex(&chr("a"), Some("a"), false, false, false, false, f, 1).unwrap(), b"a");
        assert_eq!(encode_key_ex(&named(NamedKey::Space), Some(" "), false, false, false, false, f, 1).unwrap(), b" ");
        // Modified keys: mods = 1 + shift + 2*alt + 4*ctrl.
        assert_eq!(encode_key_ex(&chr("a"), Some("\u{1}"), true, false, false, false, f, 1).unwrap(), b"\x1b[97;5u");
        assert_eq!(encode_key_ex(&chr("x"), Some("x"), false, true, false, false, f, 1).unwrap(), b"\x1b[120;3u");
        // Shift-only printable keys stay legacy text (base key unknown to client).
        assert_eq!(encode_key_ex(&chr("A"), Some("A"), false, false, true, false, f, 1).unwrap(), b"A");
        assert_eq!(encode_key_ex(&chr("("), Some("("), false, false, true, false, f, 1).unwrap(), b"(");
        assert_eq!(encode_key_ex(&chr("a"), None, true, true, false, false, f, 1).unwrap(), b"\x1b[97;7u");
        // Ctrl+Space and modified Enter go through CSI u too.
        assert_eq!(encode_key_ex(&named(NamedKey::Space), Some(" "), true, false, false, false, f, 1).unwrap(), b"\x1b[32;5u");
        assert_eq!(encode_key_ex(&named(NamedKey::Enter), None, false, true, false, false, f, 1).unwrap(), b"\x1b[13;3u");
        // Arrows/nav keep legacy forms with modifiers; plain arrows keep app_cursor.
        assert_eq!(encode_key_ex(&named(NamedKey::ArrowUp), None, false, false, false, false, f, 1).unwrap(), b"\x1b[A");
        assert_eq!(encode_key_ex(&named(NamedKey::ArrowUp), None, false, false, false, true, f, 1).unwrap(), b"\x1bOA");
        assert_eq!(encode_key_ex(&named(NamedKey::ArrowUp), None, true, false, false, false, f, 1).unwrap(), b"\x1b[1;5A");
        assert_eq!(encode_key_ex(&named(NamedKey::Delete), None, false, true, false, false, f, 1).unwrap(), b"\x1b[3;3~");
        // F-keys: plain legacy.
        assert_eq!(encode_key_ex(&named(NamedKey::F1), None, false, false, false, false, f, 1).unwrap(), b"\x1bOP");
        assert_eq!(encode_key_ex(&named(NamedKey::F5), None, false, false, false, false, f, 1).unwrap(), b"\x1b[15~");
        // flags == 0 is unchanged legacy behaviour.
        assert_eq!(encode_key_ex(&named(NamedKey::Escape), None, false, false, false, false, 0, 1).unwrap(), vec![0x1b]);
        assert_eq!(encode_key_ex(&chr("a"), Some("\u{1}"), true, false, false, false, 0, 1).unwrap(), vec![0x01]);
    }

    #[test]
    fn kitty_all_keys_and_event_types() {
        let all = KITTY_ALL_KEYS;
        assert_eq!(encode_key_ex(&chr("a"), Some("a"), false, false, false, false, all, 1).unwrap(), b"\x1b[97u");
        assert_eq!(encode_key_ex(&chr("A"), Some("A"), false, false, true, false, all, 1).unwrap(), b"\x1b[65;2u");
        assert_eq!(encode_key_ex(&chr("a"), Some("\u{1}"), true, false, false, false, all, 1).unwrap(), b"\x1b[97;5u");
        assert_eq!(encode_key_ex(&named(NamedKey::ArrowUp), None, false, false, false, false, all, 1).unwrap(), b"\x1b[57352u");
        assert_eq!(encode_key_ex(&named(NamedKey::Escape), None, false, false, false, false, all, 1).unwrap(), b"\x1b[27u");
        assert_eq!(encode_key_ex(&named(NamedKey::F1), None, false, false, false, false, all, 1).unwrap(), b"\x1b[57364u");

        // Report event types: press keeps plain, repeat has :2, release has :3.
        let ev = KITTY_REPORT_EVENTS;
        assert_eq!(encode_key_ex(&chr("a"), Some("a"), false, false, false, false, ev, 1).unwrap(), b"a");
        assert_eq!(encode_key_ex(&chr("a"), Some("a"), false, false, false, false, ev, 2).unwrap(), b"\x1b[97;1:2u");
        assert_eq!(encode_key_ex(&chr("a"), None, false, false, false, false, ev, 3).unwrap(), b"\x1b[97;1:3u");
        // release events are suppressed when the flag is off.
        assert_eq!(encode_key_ex(&chr("a"), None, false, false, false, false, KITTY_DISAMBIGUATE, 3), None);
        // report + disambiguate: Escape press/repeat/release.
        let evd = KITTY_REPORT_EVENTS | KITTY_DISAMBIGUATE;
        assert_eq!(encode_key_ex(&named(NamedKey::Escape), None, false, false, false, false, evd, 1).unwrap(), b"\x1b[27u");
        assert_eq!(encode_key_ex(&named(NamedKey::Escape), None, false, false, false, false, evd, 2).unwrap(), b"\x1b[27;1:2u");
        assert_eq!(encode_key_ex(&named(NamedKey::Escape), None, false, false, false, false, evd, 3).unwrap(), b"\x1b[27;1:3u");
        // Arrows report events via legacy CSI with `:ev`.
        assert_eq!(encode_key_ex(&named(NamedKey::ArrowUp), None, false, false, false, false, evd, 1).unwrap(), b"\x1b[A");
        assert_eq!(encode_key_ex(&named(NamedKey::ArrowUp), None, false, false, false, false, evd, 3).unwrap(), b"\x1b[1;1:3A");
        // Ctrl+arrow with event type and modifiers.
        assert_eq!(encode_key_ex(&named(NamedKey::ArrowDown), None, true, false, false, false, evd, 3).unwrap(), b"\x1b[1;5:3B");
    }

    #[test]
    fn kitty_alternate_keys_bit2() {
        // bit2 alone: Shift on an ASCII letter reports base:shifted per kitty.
        let alt = KITTY_ALTERNATE_KEYS;
        assert_eq!(encode_key_ex(&chr("A"), Some("A"), false, false, true, false, alt, 1).unwrap(), b"\x1b[97:65;2u");
        // Shifted punctuation keeps legacy text (base-layout key unknown).
        assert_eq!(encode_key_ex(&chr("("), Some("("), false, false, true, false, alt, 1).unwrap(), b"(");
        // Alt on a printable key goes through CSI u too: mods = 1 + 2 = 3.
        assert_eq!(encode_key_ex(&chr("x"), Some("x"), false, true, false, false, alt, 1).unwrap(), b"\x1b[120;3u");
        // Plain keys stay legacy bytes with bit2 alone.
        assert_eq!(encode_key_ex(&chr("a"), Some("a"), false, false, false, false, alt, 1).unwrap(), b"a");
        // Without bit2, Shift-only keys keep the legacy UTF-8 path (fish fix).
        assert_eq!(encode_key_ex(&chr("A"), Some("A"), false, false, true, false, KITTY_DISAMBIGUATE, 1).unwrap(), b"A");
        assert_eq!(encode_key_ex(&chr("A"), Some("A"), false, false, true, false, 0, 1).unwrap(), b"A");
        // bit2 + disambiguate: same kitty alternate-key form.
        let altd = KITTY_ALTERNATE_KEYS | KITTY_DISAMBIGUATE;
        assert_eq!(encode_key_ex(&chr("A"), Some("A"), false, false, true, false, altd, 1).unwrap(), b"\x1b[97:65;2u");
        // Ctrl+Shift keeps both modifiers: mods = 1 + 1 + 4 = 6.
        assert_eq!(encode_key_ex(&chr("A"), Some("A"), true, false, true, false, altd, 1).unwrap(), b"\x1b[97:65;6u");
        // Event types combine with the alternate-key form.
        let altev = KITTY_ALTERNATE_KEYS | KITTY_REPORT_EVENTS;
        assert_eq!(encode_key_ex(&chr("A"), Some("A"), false, false, true, false, altev, 1).unwrap(), b"\x1b[97:65;2u");
        assert_eq!(encode_key_ex(&chr("A"), None, false, false, true, false, altev, 3).unwrap(), b"\x1b[97:65;2:3u");
        // Named keys are unaffected by bit2.
        assert_eq!(encode_key_ex(&named(NamedKey::Space), Some(" "), false, false, true, false, alt, 1).unwrap(), b" ");
    }

    #[test]
    fn none_when_no_text() {
        assert_eq!(encode_key(&chr("a"), None, false, false, false), None);
        assert_eq!(encode_key(&chr("a"), Some(""), false, false, false), None);
        assert_eq!(encode_key(&named(NamedKey::Shift), Some("x"), false, false, false), None);
        // Ctrl mapping still works with text None.
        assert_eq!(encode_key(&chr("q"), None, true, false, false).unwrap(), vec![0x11]);
    }
}
