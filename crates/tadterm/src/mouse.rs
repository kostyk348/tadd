//! S7: mouse reporting to PTY applications.
//!
//! `tadd_proto::Frame::mouse_mode` bits: 1000 -> 1, 1002 -> 2, 1003 -> 4,
//! 1006 -> 8. Modes:
//! * 1000 (bit 1): press / release / wheel;
//! * 1002 (bit 2): + motion while a button is held;
//! * 1003 (bit 4): + any motion (also without a button);
//! * 1006 (bit 8): SGR encoding `CSI < Cb ; Cx ; Cy M` (press/motion) and
//!   `... m` (release); otherwise legacy X10 `CSI M Cb+32 Cx+32 Cy+32`
//!   (bytes clamped to 223).
//!
//! Coordinates are 1-based cells relative to the pane body `(0,0)` and are
//! clamped into the pane grid. `Cb`: button 0 left / 1 middle / 2 right,
//! +4 shift +8 alt +16 ctrl, +32 motion, wheel 64 up / 65 down.

/// `?1000h` — press/release/wheel reporting.
pub const MODE_PRESS_RELEASE: u16 = 1 << 0;
/// `?1002h` — button-event tracking (motion with a button held).
pub const MODE_BUTTON_MOTION: u16 = 1 << 1;
/// `?1003h` — any-event tracking (all motion).
pub const MODE_ANY_MOTION: u16 = 1 << 2;
/// `?1006h` — SGR mouse encoding.
pub const MODE_SGR: u16 = 1 << 3;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MouseButton {
    Left,
    Middle,
    Right,
}

impl MouseButton {
    /// Button number as used in `Cb` (left 0, middle 1, right 2).
    pub fn code(self) -> u32 {
        match self {
            MouseButton::Left => 0,
            MouseButton::Middle => 1,
            MouseButton::Right => 2,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MouseEventKind {
    Press(MouseButton),
    Release(MouseButton),
    /// Motion; `Some(button)` while that button is held, `None` otherwise.
    Motion(Option<MouseButton>),
    WheelUp,
    WheelDown,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct MouseMods {
    pub shift: bool,
    pub alt: bool,
    pub ctrl: bool,
}

impl MouseMods {
    /// Modifier bits added to `Cb`: shift 4, alt 8, ctrl 16.
    pub fn bits(self) -> u32 {
        (self.shift as u32) * 4 + (self.alt as u32) * 8 + (self.ctrl as u32) * 16
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MouseReport {
    pub kind: MouseEventKind,
    pub mods: MouseMods,
    /// Pane-local cell `(0,0)`, clamped to `cols`/`rows` when encoding.
    pub row: usize,
    pub col: usize,
    pub cols: u16,
    pub rows: u16,
}

/// Whether any tracking mode (1000/1002/1003) is enabled.
pub fn tracking_enabled(mode: u16) -> bool {
    mode & (MODE_PRESS_RELEASE | MODE_BUTTON_MOTION | MODE_ANY_MOTION) != 0
}

/// Encode one mouse event for a pane whose `Frame.mouse_mode` is `mode`.
/// Returns `None` when tracking is off or the event is not covered by the
/// active tracking mode (e.g. motion without a button under 1002).
pub fn encode_mouse(mode: u16, rep: &MouseReport) -> Option<Vec<u8>> {
    if !tracking_enabled(mode) {
        return None;
    }
    let sgr = mode & MODE_SGR != 0;
    let button_motion = mode & (MODE_BUTTON_MOTION | MODE_ANY_MOTION) != 0;
    let any_motion = mode & MODE_ANY_MOTION != 0;

    let (cb_base, release) = match rep.kind {
        MouseEventKind::Press(b) => (b.code(), false),
        // SGR release repeats the button; legacy X10 always reports 3.
        MouseEventKind::Release(b) => (if sgr { b.code() } else { 3 }, true),
        MouseEventKind::Motion(Some(b)) => {
            if !button_motion {
                return None;
            }
            (b.code() + 32, false)
        }
        MouseEventKind::Motion(None) => {
            if !any_motion {
                return None;
            }
            (3 + 32, false)
        }
        MouseEventKind::WheelUp => (64, false),
        MouseEventKind::WheelDown => (65, false),
    };
    let cb = cb_base + rep.mods.bits();

    // Clamp into the pane grid, then make coordinates 1-based.
    let cols = rep.cols as usize;
    let rows = rep.rows as usize;
    let col = if cols == 0 { 0 } else { rep.col.min(cols - 1) };
    let row = if rows == 0 { 0 } else { rep.row.min(rows - 1) };
    let cx = col + 1;
    let cy = row + 1;

    if sgr {
        let fin = if release { 'm' } else { 'M' };
        Some(format!("\x1b[<{cb};{cx};{cy}{fin}").into_bytes())
    } else {
        let byte = |v: u32| v.min(223) as u8;
        Some(vec![
            0x1b,
            b'[',
            b'M',
            byte(cb + 32),
            byte(cx as u32 + 32),
            byte(cy as u32 + 32),
        ])
    }
}

/// What the client should do with a mouse gesture inside the body of a pane
/// whose `Frame.mouse_mode` is `mode`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MouseRoute {
    /// Forward the event to the PTY as a mouse-report sequence.
    App,
    /// Alt/Shift-drag: local live-screen text selection (like xterm).
    Select,
    /// Application did not request the mouse: S5 canvas/link behaviour.
    Client,
}

/// Decide whether a body gesture goes to the app, is a local select override,
/// or keeps the normal client behaviour.
pub fn route_mouse(mode: u16, shift: bool, alt: bool) -> MouseRoute {
    if mode == 0 {
        MouseRoute::Client
    } else if shift || alt {
        MouseRoute::Select
    } else {
        MouseRoute::App
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mods(shift: bool, alt: bool, ctrl: bool) -> MouseMods {
        MouseMods { shift, alt, ctrl }
    }

    fn rep(kind: MouseEventKind, row: usize, col: usize) -> MouseReport {
        MouseReport {
            kind,
            mods: MouseMods::default(),
            row,
            col,
            cols: 80,
            rows: 24,
        }
    }

    const SGR: u16 = MODE_PRESS_RELEASE | MODE_SGR;

    #[test]
    fn sgr_press_release_buttons_and_coords() {
        // Cell (2,2) -> 1-based (3,3); left button 0.
        assert_eq!(
            encode_mouse(SGR, &rep(MouseEventKind::Press(MouseButton::Left), 2, 2)).unwrap(),
            b"\x1b[<0;3;3M"
        );
        assert_eq!(
            encode_mouse(SGR, &rep(MouseEventKind::Release(MouseButton::Left), 2, 2)).unwrap(),
            b"\x1b[<0;3;3m"
        );
        assert_eq!(
            encode_mouse(SGR, &rep(MouseEventKind::Press(MouseButton::Middle), 0, 0)).unwrap(),
            b"\x1b[<1;1;1M"
        );
        assert_eq!(
            encode_mouse(SGR, &rep(MouseEventKind::Press(MouseButton::Right), 5, 7)).unwrap(),
            b"\x1b[<2;8;6M"
        );
        assert_eq!(
            encode_mouse(SGR, &rep(MouseEventKind::Release(MouseButton::Right), 5, 7)).unwrap(),
            b"\x1b[<2;8;6m"
        );
    }

    #[test]
    fn modifiers_shift_alt_ctrl() {
        let mut r = rep(MouseEventKind::Press(MouseButton::Left), 1, 1);
        r.mods = mods(true, false, false);
        assert_eq!(encode_mouse(SGR, &r).unwrap(), b"\x1b[<4;2;2M");
        r.mods = mods(false, true, false);
        assert_eq!(encode_mouse(SGR, &r).unwrap(), b"\x1b[<8;2;2M");
        r.mods = mods(false, false, true);
        assert_eq!(encode_mouse(SGR, &r).unwrap(), b"\x1b[<16;2;2M");
        r.mods = mods(true, true, true);
        assert_eq!(encode_mouse(SGR, &r).unwrap(), b"\x1b[<28;2;2M");
        // Modifiers combine with button and motion bits.
        r.kind = MouseEventKind::Motion(Some(MouseButton::Right));
        assert_eq!(encode_mouse(MODE_BUTTON_MOTION | MODE_SGR, &r).unwrap(), b"\x1b[<62;2;2M");
    }

    #[test]
    fn wheel_up_down_with_modifiers() {
        assert_eq!(
            encode_mouse(SGR, &rep(MouseEventKind::WheelUp, 2, 2)).unwrap(),
            b"\x1b[<64;3;3M"
        );
        assert_eq!(
            encode_mouse(SGR, &rep(MouseEventKind::WheelDown, 2, 2)).unwrap(),
            b"\x1b[<65;3;3M"
        );
        let mut r = rep(MouseEventKind::WheelUp, 2, 2);
        r.mods = mods(false, false, true);
        assert_eq!(encode_mouse(SGR, &r).unwrap(), b"\x1b[<80;3;3M");
    }

    #[test]
    fn coords_clamped_to_pane_grid() {
        let mut r = rep(MouseEventKind::Press(MouseButton::Left), 99, 999);
        r.cols = 80;
        r.rows = 24;
        assert_eq!(encode_mouse(SGR, &r).unwrap(), b"\x1b[<0;80;24M");
        let mut r = rep(MouseEventKind::Press(MouseButton::Left), 0, 0);
        r.cols = 0;
        r.rows = 0;
        assert_eq!(encode_mouse(SGR, &r).unwrap(), b"\x1b[<0;1;1M");
    }

    #[test]
    fn tracking_modes_1000_1002_1003() {
        let mt = |m, kind| {
            encode_mouse(m | MODE_SGR, &rep(kind, 0, 0))
        };
        // 1000: press/release/wheel yes; any motion no.
        assert!(mt(MODE_PRESS_RELEASE, MouseEventKind::Press(MouseButton::Left)).is_some());
        assert!(mt(MODE_PRESS_RELEASE, MouseEventKind::WheelUp).is_some());
        assert_eq!(mt(MODE_PRESS_RELEASE, MouseEventKind::Motion(Some(MouseButton::Left))), None);
        assert_eq!(mt(MODE_PRESS_RELEASE, MouseEventKind::Motion(None)), None);
        // 1002: motion with button yes, motion without button no.
        assert_eq!(
            mt(MODE_BUTTON_MOTION, MouseEventKind::Motion(Some(MouseButton::Left))).unwrap(),
            b"\x1b[<32;1;1M"
        );
        assert_eq!(
            mt(MODE_BUTTON_MOTION, MouseEventKind::Motion(Some(MouseButton::Middle))).unwrap(),
            b"\x1b[<33;1;1M"
        );
        assert_eq!(mt(MODE_BUTTON_MOTION, MouseEventKind::Motion(None)), None);
        // 1003: any motion, with or without button.
        assert_eq!(
            mt(MODE_ANY_MOTION, MouseEventKind::Motion(None)).unwrap(),
            b"\x1b[<35;1;1M"
        );
        assert_eq!(
            mt(MODE_ANY_MOTION, MouseEventKind::Motion(Some(MouseButton::Right))).unwrap(),
            b"\x1b[<34;1;1M"
        );
        // 1003 implies button press/release and wheel too.
        assert!(mt(MODE_ANY_MOTION, MouseEventKind::Release(MouseButton::Left)).is_some());
    }

    #[test]
    fn legacy_x10_encoding() {
        // Mode 1000 without 1006: ESC [ M, Cb+32, Cx+32, Cy+32.
        let m = MODE_PRESS_RELEASE;
        assert_eq!(
            encode_mouse(m, &rep(MouseEventKind::Press(MouseButton::Left), 2, 2)).unwrap(),
            vec![0x1b, b'[', b'M', 32, 35, 35]
        );
        // Legacy release always uses button code 3 (byte 35 = '#').
        assert_eq!(
            encode_mouse(m, &rep(MouseEventKind::Release(MouseButton::Left), 2, 2)).unwrap(),
            vec![0x1b, b'[', b'M', 35, 35, 35]
        );
        // Wheel up/down: 64/65 + 32.
        assert_eq!(
            encode_mouse(m, &rep(MouseEventKind::WheelUp, 0, 0)).unwrap(),
            vec![0x1b, b'[', b'M', 96, 33, 33]
        );
        assert_eq!(
            encode_mouse(m, &rep(MouseEventKind::WheelDown, 0, 0)).unwrap(),
            vec![0x1b, b'[', b'M', 97, 33, 33]
        );
        // Shift+left press: (0 + 4) + 32 = 36.
        let mut r = rep(MouseEventKind::Press(MouseButton::Left), 0, 0);
        r.mods = mods(true, false, false);
        assert_eq!(encode_mouse(m, &r).unwrap(), vec![0x1b, b'[', b'M', 36, 33, 33]);
        // Motion with button under 1002 legacy: 32+0+32 = 64.
        assert_eq!(
            encode_mouse(MODE_BUTTON_MOTION, &rep(MouseEventKind::Motion(Some(MouseButton::Left)), 0, 0))
                .unwrap(),
            vec![0x1b, b'[', b'M', 64, 33, 33]
        );
    }

    #[test]
    fn legacy_coords_and_cb_clamped_to_223() {
        let mut r = rep(MouseEventKind::Press(MouseButton::Left), 300, 400);
        r.cols = 500;
        r.rows = 500;
        let out = encode_mouse(MODE_PRESS_RELEASE, &r).unwrap();
        assert_eq!(out, vec![0x1b, b'[', b'M', 32, 223, 223]);
        let mut r = rep(MouseEventKind::Press(MouseButton::Left), 299, 299);
        r.cols = 400;
        r.rows = 400;
        // 300 + 32 = 332 -> clamped to 223.
        let out = encode_mouse(MODE_PRESS_RELEASE, &r).unwrap();
        assert_eq!(&out[3..], &[32, 223, 223]);
        // Just under the clamp: cell 190 -> 191 + 32 = 223.
        let mut r = rep(MouseEventKind::Press(MouseButton::Left), 0, 190);
        r.cols = 300;
        let out = encode_mouse(MODE_PRESS_RELEASE, &r).unwrap();
        assert_eq!(out[4], 223);
    }

    #[test]
    fn disabled_modes_encode_nothing() {
        assert_eq!(encode_mouse(0, &rep(MouseEventKind::Press(MouseButton::Left), 0, 0)), None);
        assert_eq!(encode_mouse(0, &rep(MouseEventKind::WheelUp, 0, 0)), None);
        // SGR bit alone without any tracking mode: nothing is reported.
        assert_eq!(encode_mouse(MODE_SGR, &rep(MouseEventKind::Press(MouseButton::Left), 0, 0)), None);
        assert_eq!(encode_mouse(MODE_SGR, &rep(MouseEventKind::WheelUp, 0, 0)), None);
    }

    #[test]
    fn routing_decision() {
        // No mouse mode: S5 client behaviour, even with modifiers.
        assert_eq!(route_mouse(0, false, false), MouseRoute::Client);
        assert_eq!(route_mouse(0, true, false), MouseRoute::Client);
        assert_eq!(route_mouse(0, false, true), MouseRoute::Client);
        // Mouse mode active: plain gestures go to the app.
        assert_eq!(route_mouse(MODE_PRESS_RELEASE | MODE_SGR, false, false), MouseRoute::App);
        assert_eq!(route_mouse(MODE_BUTTON_MOTION | MODE_SGR, false, false), MouseRoute::App);
        assert_eq!(route_mouse(MODE_ANY_MOTION | MODE_SGR, false, false), MouseRoute::App);
        assert_eq!(route_mouse(MODE_SGR, false, false), MouseRoute::App);
        // Alt or Shift override for local selection.
        assert_eq!(route_mouse(MODE_PRESS_RELEASE | MODE_SGR, true, false), MouseRoute::Select);
        assert_eq!(route_mouse(MODE_PRESS_RELEASE | MODE_SGR, false, true), MouseRoute::Select);
        assert_eq!(route_mouse(MODE_PRESS_RELEASE | MODE_SGR, true, true), MouseRoute::Select);
        assert!(tracking_enabled(MODE_PRESS_RELEASE));
        assert!(!tracking_enabled(MODE_SGR));
        assert!(!tracking_enabled(0));
    }
}
