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
    fn none_when_no_text() {
        assert_eq!(encode_key(&chr("a"), None, false, false, false), None);
        assert_eq!(encode_key(&chr("a"), Some(""), false, false, false), None);
        assert_eq!(encode_key(&named(NamedKey::Shift), Some("x"), false, false, false), None);
        // Ctrl mapping still works with text None.
        assert_eq!(encode_key(&chr("q"), None, true, false, false).unwrap(), vec![0x11]);
    }
}
