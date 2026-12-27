//! S6: pure basic IME handling (no winit, no daemon). The winit window maps
//! `WindowEvent::Ime(..)` onto [`ImeEvent`] 1:1 and calls [`ImeState::handle`];
//! the app sends the returned bytes through the normal `input` RPC and renders
//! the preedit string in the HUD (never into the PTY).
//!
//! Honest scope: this is the *basic* IME path (commit / preedit / enabled).
//! There is no candidate-window positioning (`set_ime_cursor_area`), no
//! surrounding-text, and no live ibus/fcitx daemon on the test box — the logic
//! here is unit-tested only.

/// IME event as delivered by the window backend (mirrors `winit::event::Ime`
/// without depending on winit, so the handling stays pure and testable).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ImeEvent {
    /// Input method became available for this window.
    Enabled,
    /// Input method was deactivated (also clears any pending preedit).
    Disabled,
    /// Final text: send these bytes to the focused pane (empty is ignored).
    Commit(String),
    /// Composition in progress: shown in the HUD only, no PTY insert.
    Preedit(String),
}

/// What the app should do after [`ImeState::handle`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ImeOutcome {
    /// Send these bytes to the focused pane (non-empty; UTF-8 encoded).
    Input(Vec<u8>),
    /// `enabled` flag changed (for the optional HUD indicator).
    Enabled(bool),
    /// Preedit changed (set, updated or cleared) — redraw the HUD.
    Preedit,
    /// Nothing to send and nothing visible changed (e.g. empty commit).
    Ignored,
}

/// Pure IME state: enabled flag + current preedit string.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ImeState {
    enabled: bool,
    preedit: String,
}

impl ImeState {
    pub fn new() -> ImeState {
        ImeState::default()
    }

    pub fn is_enabled(&self) -> bool {
        self.enabled
    }

    /// Current preedit text (`None` when empty).
    pub fn preedit(&self) -> Option<&str> {
        if self.preedit.is_empty() {
            None
        } else {
            Some(self.preedit.as_str())
        }
    }

    /// Handle one IME event. Pure: no I/O, no winit.
    ///
    /// * `Commit(text)` — clears any preedit; empty text yields
    ///   [`ImeOutcome::Ignored`], otherwise the UTF-8 bytes to send.
    /// * `Preedit(text)` — stores the composition string; empty clears it.
    ///   Never produces input bytes.
    /// * `Enabled` / `Disabled` — toggles the flag; `Disabled` clears preedit.
    pub fn handle(&mut self, ev: ImeEvent) -> ImeOutcome {
        match ev {
            ImeEvent::Enabled => {
                self.enabled = true;
                ImeOutcome::Enabled(true)
            }
            ImeEvent::Disabled => {
                self.enabled = false;
                self.preedit.clear();
                ImeOutcome::Enabled(false)
            }
            ImeEvent::Preedit(text) => {
                self.preedit = text;
                ImeOutcome::Preedit
            }
            ImeEvent::Commit(text) => {
                self.preedit.clear();
                if text.is_empty() {
                    ImeOutcome::Ignored
                } else {
                    ImeOutcome::Input(text.into_bytes())
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ime_commit_sends_utf8_bytes_to_pane() {
        let mut st = ImeState::new();
        // Latin commit.
        assert_eq!(st.handle(ImeEvent::Commit("hi".into())), ImeOutcome::Input(b"hi".to_vec()));
        // Cyrillic (UTF-8, multi-byte) passes through byte-exact.
        let out = st.handle(ImeEvent::Commit("привет".into()));
        match out {
            ImeOutcome::Input(bytes) => {
                assert_eq!(bytes, "привет".as_bytes().to_vec());
                assert_eq!(String::from_utf8(bytes).unwrap(), "привет");
            }
            other => panic!("expected Input, got {other:?}"),
        }
        // CJK + spaces + punctuation are untouched too.
        let out = st.handle(ImeEvent::Commit("日本語 ok!".into()));
        assert_eq!(out, ImeOutcome::Input("日本語 ok!".as_bytes().to_vec()));
    }

    #[test]
    fn ime_empty_commit_is_ignored() {
        let mut st = ImeState::new();
        assert!(matches!(st.handle(ImeEvent::Commit(String::new())), ImeOutcome::Ignored));
        // An empty commit does not disturb the enabled flag, and it clears
        // any stale preedit (composition ended with nothing to commit).
        st.handle(ImeEvent::Enabled);
        st.handle(ImeEvent::Preedit("a".into()));
        assert_eq!(st.handle(ImeEvent::Commit(String::new())), ImeOutcome::Ignored);
        assert!(st.is_enabled());
        assert_eq!(st.preedit(), None);
    }

    #[test]
    fn ime_preedit_sets_updates_and_clears_without_input() {
        let mut st = ImeState::new();
        assert_eq!(st.preedit(), None);
        // Start composing: stored, not sent.
        assert_eq!(st.handle(ImeEvent::Preedit("п".into())), ImeOutcome::Preedit);
        assert_eq!(st.preedit(), Some("п"));
        // Update.
        assert_eq!(st.handle(ImeEvent::Preedit("при".into())), ImeOutcome::Preedit);
        assert_eq!(st.preedit(), Some("при"));
        // Empty preedit clears it (composition cancelled).
        assert_eq!(st.handle(ImeEvent::Preedit(String::new())), ImeOutcome::Preedit);
        assert_eq!(st.preedit(), None);
        // No preedit event ever produces Input bytes.
        let mut st2 = ImeState::new();
        for s in ["a", "ab", "abc", ""] {
            assert!(!matches!(st2.handle(ImeEvent::Preedit(s.into())), ImeOutcome::Input(_)));
        }
    }

    #[test]
    fn ime_commit_clears_preedit() {
        let mut st = ImeState::new();
        st.handle(ImeEvent::Preedit("пр".into()));
        assert_eq!(st.preedit(), Some("пр"));
        let out = st.handle(ImeEvent::Commit("привет".into()));
        assert_eq!(out, ImeOutcome::Input("привет".as_bytes().to_vec()));
        assert_eq!(st.preedit(), None);
    }

    #[test]
    fn ime_enabled_disabled_flags_and_disable_clears_preedit() {
        let mut st = ImeState::new();
        assert!(!st.is_enabled());
        assert_eq!(st.handle(ImeEvent::Enabled), ImeOutcome::Enabled(true));
        assert!(st.is_enabled());
        st.handle(ImeEvent::Preedit("x".into()));
        assert_eq!(st.handle(ImeEvent::Disabled), ImeOutcome::Enabled(false));
        assert!(!st.is_enabled());
        assert_eq!(st.preedit(), None);
        // Re-enable works after disable.
        assert_eq!(st.handle(ImeEvent::Enabled), ImeOutcome::Enabled(true));
        assert!(st.is_enabled());
    }

    #[test]
    fn ime_sequence_enable_preedit_commit_like_a_real_composition() {
        let mut st = ImeState::new();
        let mut sent: Vec<u8> = Vec::new();
        let seq = [
            ImeEvent::Enabled,
            ImeEvent::Preedit("с".into()),
            ImeEvent::Preedit("сл".into()),
            ImeEvent::Preedit("слов".into()),
            ImeEvent::Preedit(String::new()),
            ImeEvent::Commit("слово".into()),
            ImeEvent::Commit(String::new()),
        ];
        for ev in seq {
            if let ImeOutcome::Input(bytes) = st.handle(ev) {
                sent.extend_from_slice(&bytes);
            }
        }
        assert_eq!(String::from_utf8(sent).unwrap(), "слово");
        assert_eq!(st.preedit(), None);
    }
}
