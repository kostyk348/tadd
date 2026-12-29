//! winit 0.30 application: S1 canvas client (model, events, prefix keys,
//! mouse drag/resize/pan/zoom, camera debounce) + softbuffer presentation.

use std::collections::HashMap;
use std::num::NonZeroU32;
use std::rc::Rc;
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

use winit::application::ApplicationHandler;
use winit::dpi::LogicalSize;
use winit::event::{ElementState, Ime, MouseButton, MouseScrollDelta, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy};
use winit::keyboard::{Key, ModifiersState, NamedKey};
use winit::window::{Window, WindowId};

use tadd_proto::{Bookmark, Camera, Frame, PaneInfo, SearchMatch, Stats, World};

use crate::blocks::{
    ai_prompt, first_nonempty_line, provider_cmd, run_ai, AiKind, AiOverlay, AiState, BlockCard,
    BlocksOverlay, AI_TIMEOUT, BLOCKS_MAX_VISIBLE,
};
use crate::canvas::{render_canvas_into, CanvasCache, CanvasState, PanePreview};
use crate::client::{ClientHandle, ClientMsg};
use crate::copyview::{
    cycle_bookmark, next_bookmark_name, reset_selections_on_resize, toggle_cluster_broadcast,
    CopyView, LiveSelection, SearchOverlay,
};
use crate::font::Font;
use crate::ime::{ImeEvent, ImeOutcome, ImeState};
use crate::keys::{encode_key_ex, is_prefix_key, prefix_command, PrefixCmd, KITTY_REPORT_EVENTS};
use crate::mouse::{
    encode_mouse, route_mouse, MouseButton as TMouseButton, MouseEventKind, MouseMods, MouseReport,
    MouseRoute,
};
use crate::layout::{
    center_on_pane, cycle_focus, direction_focus, ensure_pane_visible, fit_all, fit_pane,
    geometry_changes, hit_test, minimap_map, minimap_rect, next_zoom_step, zoom_at, zoom_center, Hit,
    MIN_COLS, MIN_ROWS,
};
use crate::render::Theme;

/// Camera debounce before pushing `camera.set` to the daemon.
const CAMERA_DEBOUNCE: Duration = Duration::from_millis(400);
const DOUBLE_CLICK: Duration = Duration::from_millis(350);
/// Cursor blink half-period for blinking DECSCUSR shapes (0/1/3/5).
const BLINK_MS: u64 = 530;

pub enum UserEvent {
    Client(ClientMsg),
    /// S3: background AI provider finished (id = request id, stale ignored).
    AiDone { id: u64, result: Result<String, String> },
}

/// Initial state passed to [`run_window`].
pub struct StartState {
    pub title: String,
    pub font: Font,
    pub theme: Theme,
    pub world: World,
    pub frames: HashMap<u32, Frame>,
    pub stats: Option<Stats>,
    pub client: Option<ClientHandle>,
    pub rx: Option<Receiver<ClientMsg>>,
}

struct WindowState {
    window: Rc<Window>,
    _context: softbuffer::Context<Rc<Window>>,
    surface: softbuffer::Surface<Rc<Window>, Rc<Window>>,
    mods: ModifiersState,
    surface_size: (u32, u32),
    size: (u32, u32),
}

#[derive(Clone)]
struct Present {
    pane: u32,
    saved: Camera,
}

#[derive(Clone, Copy)]
enum DragKind {
    Move { pane: u32, ox: i32, oy: i32, cols: u16, rows: u16 },
    Resize { pane: u32, ox: i32, oy: i32, ocols: u16, orows: u16 },
    Pan,
    /// S4: drag selection in the scroll/copy view.
    Select,
    /// S5: press on a pane body; becomes a live-screen rectangular selection
    /// when the mouse moves, or a link click on release without drag.
    /// S7: `allow_link` is false for Alt/Shift-drag selection override while
    /// the app owns the mouse (clicks must not open links then).
    LiveSelect { pane: u32, row: usize, col: usize, allow_link: bool },
    /// S7: press inside a pane body whose app enabled mouse reporting; motion
    /// (1002/1003) and release are forwarded to the PTY until release.
    AppMouse { pane: u32, button: TMouseButton, last_row: usize, last_col: usize },
}

#[derive(Clone, Copy)]
struct Drag {
    kind: DragKind,
    start_px: (f64, f64),
    start_cam: Camera,
}

pub struct Model {
    world: World,
    frames: HashMap<u32, Frame>,
    stats: Option<Stats>,
    camera: Camera,
    present: Option<Present>,
    help: bool,
    prefix_pending: bool,
    drag: Option<Drag>,
    preview: Option<PanePreview>,
    camera_dirty_at: Option<Instant>,
    frame_ms: f32,
    cursor: (f64, f64),
    last_click: Option<(Instant, f64, f64)>,
    base_cw: u32,
    base_ch: u32,
    base_px: f32,
    title: String,
    /// S2: active copy/scroll view (`[`).
    scroll: Option<CopyView>,
    /// S2: `/` search overlay.
    search: Option<SearchOverlay>,
    /// S2: transient bottom-left status (bookmark name, errors).
    status: Option<(String, Instant)>,
    /// S2: next bookmark to jump to on `B`.
    bookmark_idx: usize,
    /// S3: command blocks journal overlay.
    blocks: Option<BlocksOverlay>,
    /// S3: read-only block card overlay.
    card: Option<BlockCard>,
    /// S3: AI explain/fix overlay.
    ai: Option<AiOverlay>,
    /// S3: next AI request id.
    next_ai_id: u64,
    /// S5: rectangular selection on one pane's live screen.
    live_sel: Option<LiveSelection>,
    /// S5: last computed hovered hyperlink cell (pane, row, col).
    hover_link: Option<(u32, usize, usize)>,
    /// S7: last pane cell reported for 1003 hover motion (dedupe).
    hover_mouse_cell: Option<(u32, usize, usize)>,
    /// S6: basic IME state (enabled flag + preedit shown in the HUD).
    ime: ImeState,
    /// S8: pending split/pane-new request; used to bring the new pane into view.
    pending_split: Option<Instant>,
    /// S8: OSC 52 opt-in clipboard state (env + per-pane applied seq).
    osc52: crate::osc52::Osc52State,
}

impl Model {
    fn focused(&self) -> Option<u32> {
        self.world.focus
    }

    fn pane(&self, id: u32) -> Option<&PaneInfo> {
        self.world.panes.iter().find(|p| p.id == id)
    }

    fn view(&self, w: u32, h: u32) -> crate::layout::View {
        crate::layout::View::new(w, h, self.base_cw, self.base_ch, self.base_px, self.camera)
    }

    fn mark_camera_dirty(&mut self) {
        self.camera_dirty_at = Some(Instant::now());
    }

    fn center_focused(&mut self, w: u32, h: u32) {
        if let Some(p) = self.focused().and_then(|id| self.pane(id)).cloned() {
            self.camera = center_on_pane(&p, w, h, self.base_cw, self.base_ch, self.camera.zoom);
            self.mark_camera_dirty();
            // S6: a camera-fit changes the on-screen layout; stale selections go.
            self.clear_selections();
        }
    }

    fn fit_all(&mut self, w: u32, h: u32) {
        self.camera = fit_all(&self.world.panes, w, h, self.base_cw, self.base_ch);
        self.mark_camera_dirty();
        self.clear_selections();
    }

    fn zoom_to(&mut self, w: u32, h: u32, z: f32, at: Option<(f32, f32)>) {
        self.camera = match at {
            Some((sx, sy)) => zoom_at(self.camera, sx, sy, z, self.base_cw, self.base_ch),
            None => zoom_center(self.camera, w, h, self.base_cw, self.base_ch, z),
        };
        self.mark_camera_dirty();
        self.clear_selections();
    }

    fn toggle_present(&mut self, w: u32, h: u32) {
        if let Some(p) = self.present.take() {
            self.camera = p.saved;
            self.mark_camera_dirty();
            self.clear_selections();
            return;
        }
        let Some(id) = self.focused() else { return };
        let Some(pane) = self.pane(id).cloned() else { return };
        let saved = self.camera;
        self.present = Some(Present { pane: id, saved });
        self.camera = fit_pane(&pane, w, h, self.base_cw, self.base_ch);
        self.mark_camera_dirty();
        self.clear_selections();
    }

    /// S6: drop all selections (layout/resize/camera-fit invalidated their
    /// coordinates). The scroll view stays open; only its selection is cleared.
    fn clear_selections(&mut self) {
        self.live_sel = None;
        if let Some(cv) = self.scroll.as_mut() {
            cv.clear_selection();
        }
    }

    /// S6: after a layout update, drop only selections belonging to panes
    /// whose geometry changed, so selections on untouched panes survive.
    fn reset_selections_for(&mut self, resized: &[u32]) {
        reset_selections_on_resize(resized, &mut self.live_sel, &mut self.scroll);
    }

    fn focus_pane_local(&mut self, id: u32) {
        if self.world.focus != Some(id) {
            // S5: focus change drops any live-screen selection.
            self.live_sel = None;
        }
        if let Some(p) = self.world.panes.iter_mut().find(|p| p.id == id) {
            p.attention = false;
        }
        self.world.focus = Some(id);
    }

    fn set_status(&mut self, s: impl Into<String>) {
        self.status = Some((s.into(), Instant::now()));
    }

    /// Transient status shown for 3 seconds (bookmark names, errors).
    fn status_text(&self) -> Option<&str> {
        self.status
            .as_ref()
            .and_then(|(s, t)| if t.elapsed() < Duration::from_secs(3) { Some(s.as_str()) } else { None })
    }
}

/// Modifier-only keys never complete a prefix command.
fn is_modifier_key(k: &Key) -> bool {
    matches!(
        k,
        Key::Named(
            NamedKey::Alt
                | NamedKey::AltGraph
                | NamedKey::CapsLock
                | NamedKey::Control
                | NamedKey::Fn
                | NamedKey::FnLock
                | NamedKey::Meta
                | NamedKey::NumLock
                | NamedKey::ScrollLock
                | NamedKey::Shift
                | NamedKey::Super
                | NamedKey::Symbol
        )
    )
}

pub struct App {
    model: Model,
    cache: CanvasCache,
    theme: Theme,
    client: Option<ClientHandle>,
    win: Option<WindowState>,
    proxy: EventLoopProxy<UserEvent>,
    /// Reused full-frame pixel buffer (avoids a per-frame allocation).
    pixels: Vec<u32>,
    /// Start instant for the cursor blink phase.
    blink_start: Instant,
}

pub fn local_hhmm() -> String {
    unsafe {
        let t = libc::time(std::ptr::null_mut());
        let mut tm: libc::tm = std::mem::zeroed();
        if libc::localtime_r(&t, &mut tm).is_null() {
            return "--:--".to_string();
        }
        format!("{:02}:{:02}", tm.tm_hour, tm.tm_min)
    }
}

fn camera_differs(a: &Camera, b: &Camera) -> bool {
    (a.x - b.x).abs() > 1e-3 || (a.y - b.y).abs() > 1e-3 || (a.zoom - b.zoom).abs() > 1e-3
}

fn effective_panes(world: &World, preview: Option<PanePreview>) -> Vec<PaneInfo> {
    let mut panes = world.panes.clone();
    if let Some(pv) = preview {
        for p in panes.iter_mut() {
            if p.id == pv.pane {
                p.x = pv.x;
                p.y = pv.y;
                p.cols = pv.cols;
                p.rows = pv.rows;
            }
        }
    }
    panes
}

impl App {
    pub fn new(start: StartState, proxy: EventLoopProxy<UserEvent>) -> App {
        if let Some(rx) = start.rx {
            let p = proxy.clone();
            std::thread::spawn(move || {
                while let Ok(msg) = rx.recv() {
                    if p.send_event(UserEvent::Client(msg)).is_err() {
                        break;
                    }
                }
            });
        }
        let base_px = start.font.size.round().clamp(6.0, 96.0);
        let base_font = start.font.scaled(base_px);
        let base_cw = base_font.cell_w.max(1);
        let base_ch = base_font.cell_h.max(1);
        let cache = CanvasCache::new(start.font);
        let camera = start.world.camera;
        let model = Model {
            world: start.world,
            frames: start.frames,
            stats: start.stats,
            camera,
            present: None,
            help: false,
            prefix_pending: false,
            drag: None,
            preview: None,
            camera_dirty_at: None,
            frame_ms: 0.0,
            cursor: (0.0, 0.0),
            last_click: None,
            base_cw,
            base_ch,
            base_px,
            title: start.title,
            scroll: None,
            search: None,
            status: None,
            bookmark_idx: 0,
            blocks: None,
            card: None,
            ai: None,
            next_ai_id: 1,
            live_sel: None,
            hover_link: None,
            hover_mouse_cell: None,
            ime: ImeState::new(),
            pending_split: None,
            osc52: crate::osc52::Osc52State::from_env(),
        };
        App {
            model,
            cache,
            theme: start.theme,
            client: start.client,
            win: None,
            proxy,
            pixels: Vec::new(),
            blink_start: Instant::now(),
        }
    }

    fn window_size(&self) -> (u32, u32) {
        self.win.as_ref().map(|w| w.size).unwrap_or((1200, 800))
    }

    fn redraw(&mut self) {
        let Some(st) = &mut self.win else { return };
        let (fw, fh) = st.size;
        if fw == 0 || fh == 0 {
            return;
        }
        if st.surface_size != (fw, fh) {
            let (Some(w), Some(h)) = (NonZeroU32::new(fw), NonZeroU32::new(fh)) else { return };
            if st.surface.resize(w, h).is_err() {
                return;
            }
            st.surface_size = (fw, fh);
        }
        let clock = local_hhmm();
        let t0 = Instant::now();
        let phase = (self.blink_start.elapsed().as_millis() as u64 / BLINK_MS) % 2 == 0;
        self.cache.blink_on = phase;
        let hover_link = self.model.hover_link;
        let (w, h) = {
            let state = CanvasState {
                world: &self.model.world,
                frames: &self.model.frames,
                stats: self.model.stats.as_ref(),
                camera: self.model.camera,
                theme: &self.theme,
                help: self.model.help,
                prefix_pending: self.model.prefix_pending,
                frame_ms: self.model.frame_ms,
                clock,
                preview: self.model.preview,
                scroll: self.model.scroll.as_ref(),
                search: self.model.search.as_ref(),
                blocks: self.model.blocks.as_ref(),
                card: self.model.card.as_ref(),
                ai: self.model.ai.as_ref(),
                status: self.model.status_text(),
                live_sel: self.model.live_sel.as_ref(),
                hover_link,
                ime_preedit: self.model.ime.preedit(),
                ime_enabled: self.model.ime.is_enabled(),
            };
            render_canvas_into(&mut self.cache, &state, fw, fh, &mut self.pixels)
        };
        self.model.frame_ms = t0.elapsed().as_secs_f32() * 1000.0;
        if w == 0 || h == 0 {
            return;
        }
        let Ok(mut buffer) = st.surface.buffer_mut() else { return };
        let bw = fw.min(w) as usize;
        let bh = fh.min(h) as usize;
        for y in 0..bh {
            let src = y * w as usize;
            let dst = y * fw as usize;
            buffer[dst..dst + bw].copy_from_slice(&self.pixels[src..src + bw]);
        }
        let _ = buffer.present();
    }

    fn on_msg(&mut self, event_loop: &ActiveEventLoop, msg: ClientMsg) {
        match msg {
            ClientMsg::Frame(f) => {
                self.apply_osc52(&f);
                self.model.frames.insert(f.pane, f);
                if let Some(st) = &self.win {
                    st.window.request_redraw();
                }
            }
            ClientMsg::Layout(w) => {
                let (vw, vh) = self.window_size();
                let server_cam = w.camera;
                let focus_changed = self.model.world.focus != w.focus;
                // S8: new panes in this layout (split / pane.new) and changed geometry.
                let old_ids: Vec<u32> = self.model.world.panes.iter().map(|p| p.id).collect();
                let new_panes: Vec<PaneInfo> =
                    w.panes.iter().filter(|p| !old_ids.contains(&p.id)).cloned().collect();
                // S6: panes whose geometry (x/y/cols/rows) changed — selections
                // on them carry stale coordinates and must be dropped.
                let geometry = geometry_changes(&self.model.world.panes, &w.panes);
                self.model.world = w;
                if focus_changed {
                    // S5: a focus change resets the live-screen selection.
                    self.model.live_sel = None;
                }
                if !geometry.is_empty() {
                    self.model.reset_selections_for(&geometry);
                }
                let ids: Vec<u32> = self.model.world.panes.iter().map(|p| p.id).collect();
                self.model.frames.retain(|id, _| ids.contains(id));
                if let Some(cv) = &self.model.scroll {
                    if !ids.contains(&cv.pane) {
                        self.model.scroll = None;
                    }
                }
                // S8: the open scroll view follows its pane's geometry changes
                // (resize/reflow): re-fetch the snapshot, keep offset clamped,
                // stay open.
                if let Some(cv) = &self.model.scroll {
                    if geometry.contains(&cv.pane) {
                        let pane = cv.pane;
                        self.refresh_scroll(pane);
                    }
                }
                if let Some(sel) = &self.model.live_sel {
                    if !ids.contains(&sel.pane) {
                        self.model.live_sel = None;
                    }
                }
                // Accept the server camera only when not dragging and no unsent
                // local camera change is pending (prevents ping-pong).
                if self.model.drag.is_none()
                    && self.model.camera_dirty_at.is_none()
                    && camera_differs(&server_cam, &self.model.camera)
                {
                    self.model.camera = server_cam;
                }
                // Present mode survives layout changes; refit on the pane.
                if let Some(pres) = self.model.present.clone() {
                    let pane = self
                        .model
                        .world
                        .panes
                        .iter()
                        .find(|p| p.id == pres.pane)
                        .or_else(|| self.model.focused().and_then(|id| self.model.pane(id)))
                        .cloned();
                    if let Some(pane) = pane {
                        self.model.present = Some(Present { pane: pane.id, saved: pres.saved });
                        self.model.camera = fit_pane(
                            &pane,
                            vw,
                            vh,
                            self.model.base_cw,
                            self.model.base_ch,
                        );
                    } else {
                        self.model.camera = pres.saved;
                        self.model.present = None;
                    }
                }
                // S8: after a split/pane-new requested from the client, bring
                // the new pane into view at the current zoom (overview is left
                // alone by `ensure_pane_visible`).
                if !new_panes.is_empty() {
                    let recent = self
                        .model
                        .pending_split
                        .map(|t| t.elapsed() < Duration::from_secs(5))
                        .unwrap_or(false);
                    if recent && self.model.drag.is_none() && self.model.present.is_none() {
                        let focus = self.model.world.focus;
                        let target = new_panes
                            .iter()
                            .find(|p| Some(p.id) == focus)
                            .unwrap_or(&new_panes[0]);
                        let cam = ensure_pane_visible(
                            target,
                            vw,
                            vh,
                            self.model.base_cw,
                            self.model.base_ch,
                            self.model.base_px,
                            self.model.camera,
                        );
                        if camera_differs(&cam, &self.model.camera) {
                            self.model.camera = cam;
                            self.model.mark_camera_dirty();
                            self.model.clear_selections();
                        }
                    }
                    self.model.pending_split = None;
                } else if self
                    .model
                    .pending_split
                    .map(|t| t.elapsed() > Duration::from_secs(5))
                    .unwrap_or(false)
                {
                    self.model.pending_split = None;
                }
                if let Some(st) = &self.win {
                    st.window.request_redraw();
                }
            }
            ClientMsg::Stats(s) => {
                for ps in &s.panes {
                    if let Some(p) = self.model.world.panes.iter_mut().find(|p| p.id == ps.pane) {
                        p.cpu_pct = ps.cpu_pct;
                    }
                }
                self.model.stats = Some(s);
                if let Some(st) = &self.win {
                    st.window.request_redraw();
                }
            }
            ClientMsg::Exit(info) => {
                if let Some(p) = self.model.world.panes.iter_mut().find(|p| p.id == info.pane) {
                    p.alive = false;
                    p.exit_code = Some(info.code);
                    p.attention = true;
                }
                if let Some(st) = &self.win {
                    st.window.request_redraw();
                }
            }
            ClientMsg::Bell(ev) => {
                if let Some(p) = self.model.world.panes.iter_mut().find(|p| p.id == ev.pane) {
                    p.attention = true;
                }
                if let Some(st) = &self.win {
                    st.window.request_redraw();
                }
            }
            ClientMsg::Disconnected(reason) => {
                eprintln!("tadterm: daemon connection closed: {}", reason);
                event_loop.exit();
            }
        }
    }

    /// S8: apply a pane's OSC 52 clipboard payload on frame updates only (scroll
    /// view frames are synthetic and never come through here). Opt-in via
    /// `TADD_OSC52=1`; each new `osc52_seq` per pane is applied once. Base64
    /// errors or clipboard tool failures go to the bottom-left status banner.
    fn apply_osc52(&mut self, f: &Frame) {
        if !self.model.osc52.enabled() {
            return;
        }
        let Some(clip) = f.osc52.as_ref() else { return };
        if !self.model.osc52.accept(f.pane, f.osc52_seq) {
            return;
        }
        match crate::osc52::decode_base64(&clip.data) {
            Ok(bytes) => match crate::clipboard::copy_bytes_to_clipboard(&bytes) {
                Ok(tool) => self.model.set_status(format!(
                    "OSC 52: {} bytes -> clipboard via {}",
                    bytes.len(),
                    tool
                )),
                Err(e) => self.model.set_status(format!("OSC 52: {e}")),
            },
            Err(e) => self.model.set_status(format!("OSC 52: {e}")),
        }
    }

    /// S8: basic IME events. Commit text goes to the focused pane through the
    /// normal `input` RPC (UTF-8 bytes, empty ignored); preedit is only stored
    /// for the HUD (never inserted into the PTY); Enabled/Disabled flips the
    /// HUD indicator. Normal (non-IME) key input is untouched.
    fn on_ime(&mut self, ev: ImeEvent) {
        let in_search_input = self.model.search.as_ref().map(|o| o.input).unwrap_or(false);
        let modal = self.model.help
            || self.model.ai.is_some()
            || self.model.card.is_some()
            || self.model.blocks.is_some()
            || self.model.scroll.is_some();
        let out = self.model.ime.handle(ev);
        if let ImeOutcome::Input(bytes) = out {
            if in_search_input {
                // Commit into the `/` query instead of the PTY.
                if let Ok(s) = std::str::from_utf8(&bytes) {
                    if let Some(ov) = self.model.search.as_mut() {
                        for ch in s.chars() {
                            if !ch.is_control() {
                                ov.typed(ch);
                            }
                        }
                    }
                }
            } else if !modal {
                if let Some(fid) = self.model.focused() {
                    if let Some(c) = &self.client {
                        let _ = c.input(fid, &bytes);
                    }
                }
            }
        }
        if let Some(st) = &self.win {
            st.window.request_redraw();
        }
    }

    /// `prefix [` — enter copy/scroll view of `pane` from `snapshot(pane, true)`.
    /// Without a client (demo), fall back to the cached frame (no scrollback).
    fn enter_scroll(&mut self, pane: u32) {
        // S5: scroll view takes over the pane; live selection is not valid there.
        self.model.live_sel = None;
        if self.client.is_some() {
            let snap = match self.client.as_ref().map(|c| c.snapshot(pane, true)) {
                Some(Ok(s)) => s,
                Some(Err(e)) => {
                    self.model.set_status(format!("scroll: {e}"));
                    return;
                }
                None => return,
            };
            self.model.scroll = Some(CopyView::from_snapshot(pane, &snap.scrollback, &snap.frame));
            self.model.search = None;
            self.model.prefix_pending = false;
            return;
        }
        if let Some(frame) = self.model.frames.get(&pane).cloned() {
            self.model.scroll = Some(CopyView::from_snapshot(pane, &[], &frame));
            self.model.search = None;
            self.model.prefix_pending = false;
        }
    }

    /// S8: refresh the open scroll view after its pane's geometry changed
    /// (resize/reflow): re-fetch `snapshot(pane, scrollback=true)` and keep the
    /// scroll offset clamped; the view stays open.
    fn refresh_scroll(&mut self, pane: u32) {
        if self.client.is_some() {
            match self.client.as_ref().map(|c| c.snapshot(pane, true)) {
                Some(Ok(s)) => {
                    if let Some(cv) = self.model.scroll.as_mut() {
                        if cv.pane == pane {
                            cv.refresh_from_snapshot(&s.scrollback, &s.frame);
                        }
                    }
                }
                Some(Err(e)) => self.model.set_status(format!("scroll refresh: {e}")),
                None => {}
            }
            return;
        }
        if let Some(frame) = self.model.frames.get(&pane).cloned() {
            if let Some(cv) = self.model.scroll.as_mut() {
                if cv.pane == pane {
                    cv.refresh_from_snapshot(&[], &frame);
                }
            }
        }
    }

    /// `/` results: Enter on a match — focus that pane (local + server),
    /// snapshot it and open the copy view centered on the matching line.
    fn jump_to_match(&mut self, m: SearchMatch) {
        self.model.search = None;
        self.model.focus_pane_local(m.pane);
        if let Some(c) = &self.client {
            let _ = c.focus(m.pane);
        }
        let snap = if self.client.is_some() {
            match self.client.as_ref().map(|c| c.snapshot(m.pane, true)) {
                Some(Ok(s)) => Some(s),
                Some(Err(e)) => {
                    self.model.set_status(format!("jump: {e}"));
                    None
                }
                None => None,
            }
        } else {
            None
        };
        let mut cv = if let Some(s) = snap {
            Some(CopyView::from_snapshot(m.pane, &s.scrollback, &s.frame))
        } else if self.client.is_none() {
            self.model
                .frames
                .get(&m.pane)
                .cloned()
                .map(|f| CopyView::from_snapshot(m.pane, &[], &f))
        } else {
            None
        };
        if let Some(cv) = cv.as_mut() {
            cv.jump_to_line(m.line as usize);
            self.model.scroll = Some(cv.clone());
        }
    }

    /// Enter in `/` input: run `search(query, None, Some(100))`.
    fn submit_search(&mut self) {
        let Some(query) = self.model.search.as_ref().map(|o| o.query.clone()) else { return };
        if query.trim().is_empty() {
            if let Some(ov) = self.model.search.as_mut() {
                ov.set_no_matches();
            }
            return;
        }
        let res = match &self.client {
            Some(c) => match c.search(&query, None, Some(100)) {
                Ok(r) => Some(r),
                Err(e) => {
                    self.model.set_status(format!("search: {e}"));
                    None
                }
            },
            None => None,
        };
        if let Some(ov) = self.model.search.as_mut() {
            match res {
                Some(r) => ov.set_results(r),
                None => ov.set_no_matches(),
            }
        }
    }

    /// `prefix s`: toggle broadcast for the focused pane's cluster.
    fn toggle_sync(&mut self) {
        let Some(focus) = self.model.focused() else { return };
        let Some(next) = toggle_cluster_broadcast(
            &self.model.world.panes,
            Some(focus),
            &self.model.world.broadcast,
        ) else {
            return;
        };
        if let Some(c) = &self.client {
            if let Err(e) = c.broadcast_set(&next) {
                self.model.set_status(format!("sync: {e}"));
                return;
            }
        }
        self.model.world.broadcast = next;
    }

    /// `prefix b`: bookmark the current camera as the next free `bN`.
    fn bookmark_add(&mut self) {
        let name = next_bookmark_name(&self.model.world.bookmarks);
        let cam = self.model.camera;
        if let Some(c) = &self.client {
            if let Err(e) = c.bookmark_add(&name, cam.x, cam.y, cam.zoom) {
                self.model.set_status(format!("bookmark: {e}"));
                return;
            }
        }
        self.model.world.bookmarks.retain(|b| b.name != name);
        self.model
            .world
            .bookmarks
            .push(Bookmark { name: name.clone(), x: cam.x, y: cam.y, zoom: cam.zoom });
        self.model.set_status(format!("bookmark {name}"));
    }

    /// `prefix B`: jump to the next bookmark (camera = bookmark pose + camera.set).
    fn bookmark_next(&mut self) {
        let Some((next_idx, bm)) =
            cycle_bookmark(&self.model.world.bookmarks, self.model.bookmark_idx).map(|(i, b)| (i, b.clone()))
        else {
            self.model.set_status("no bookmarks");
            return;
        };
        self.model.bookmark_idx = next_idx;
        let cam = Camera { x: bm.x, y: bm.y, zoom: bm.zoom };
        self.model.camera = cam;
        self.model.camera_dirty_at = None;
        self.model.present = None;
        self.model.clear_selections();
        if let Some(c) = &self.client {
            let _ = c.camera_set(cam.x, cam.y, cam.zoom);
        }
        self.model.set_status(format!("bookmark {}", bm.name));
    }

    /// `prefix u`: undelete the last closed pane (server sends layout + frame).
    fn undelete_last(&mut self) {
        if let Some(c) = &self.client {
            if let Err(e) = c.undelete(None) {
                self.model.set_status(format!("undelete: {e}"));
            }
        }
    }

    fn apply_prefix(&mut self, cmd: Option<PrefixCmd>, w: u32, h: u32) {
        let Some(cmd) = cmd else { return };
        let focus = self.model.focused();
        match cmd {
            PrefixCmd::SplitRight | PrefixCmd::SplitDown => {
                let near = focus.unwrap_or_else(|| {
                    self.model.world.panes.iter().map(|p| p.id).min().unwrap_or(0)
                });
                if let Some(c) = &self.client {
                    let dir = if matches!(cmd, PrefixCmd::SplitRight) { "right" } else { "down" };
                    if c.split(near, dir).is_ok() {
                        // S8: keep the new pane in view when the layout arrives.
                        self.model.pending_split = Some(Instant::now());
                    }
                }
            }
            PrefixCmd::Close => {
                if let Some(id) = focus {
                    if let Some(c) = &self.client {
                        let _ = c.close_pane(id);
                    }
                }
            }
            PrefixCmd::Focus(dir) => {
                if let Some(id) = direction_focus(&self.model.world.panes, focus, dir) {
                    self.model.focus_pane_local(id);
                    if let Some(c) = &self.client {
                        let _ = c.focus(id);
                    }
                }
            }
            PrefixCmd::NextFocus => {
                if let Some(id) = cycle_focus(&self.model.world.panes, focus) {
                    self.model.focus_pane_local(id);
                    if let Some(c) = &self.client {
                        let _ = c.focus(id);
                    }
                }
            }
            PrefixCmd::Present => self.model.toggle_present(w, h),
            PrefixCmd::Center => self.model.center_focused(w, h),
            PrefixCmd::FitAll => self.model.fit_all(w, h),
            PrefixCmd::Zoom100 => self.model.zoom_to(w, h, 1.0, None),
            PrefixCmd::ZoomStep => {
                let z = next_zoom_step(self.model.camera.zoom, 1);
                self.model.zoom_to(w, h, z, None);
            }
            PrefixCmd::Help => self.model.help = true,
            PrefixCmd::ScrollView => {
                if let Some(id) = focus {
                    self.enter_scroll(id);
                }
            }
            PrefixCmd::Search => {
                self.model.scroll = None;
                self.model.search = Some(SearchOverlay::new());
            }
            PrefixCmd::Sync => self.toggle_sync(),
            PrefixCmd::BookmarkAdd => self.bookmark_add(),
            PrefixCmd::BookmarkNext => self.bookmark_next(),
            PrefixCmd::Undelete => self.undelete_last(),
            PrefixCmd::Blocks => self.open_blocks(),
            PrefixCmd::Cancel => {}
        }
    }

    /// `prefix g`: fetch recent blocks (limit 200) and open the journal overlay.
    fn open_blocks(&mut self) {
        self.model.scroll = None;
        self.model.search = None;
        self.model.card = None;
        self.model.ai = None;
        let ov = match &self.client {
            Some(c) => match c.blocks_list(None, Some(200)) {
                Ok(res) => BlocksOverlay::from_result(res),
                Err(e) => BlocksOverlay::with_error(format!("blocks.list: {e}")),
            },
            None => BlocksOverlay::with_error("daemon unavailable (no connection)"),
        };
        self.model.blocks = Some(ov);
    }

    fn close_s3_overlays(&mut self) {
        self.model.ai = None;
        self.model.card = None;
        self.model.blocks = None;
    }

    /// Send one line + Enter to `pane` through the normal `input` RPC.
    fn send_to_pane(&mut self, pane: u32, line: &str) -> bool {
        let Some(c) = &self.client else {
            self.model.set_status("no daemon connection");
            return false;
        };
        let mut data = line.as_bytes().to_vec();
        data.push(b'\r');
        if let Err(e) = c.input(pane, &data) {
            self.model.set_status(format!("input: {e}"));
            return false;
        }
        true
    }

    /// `r` on the card: send the block's command + `\r` to its pane, close overlays.
    fn rerun_card(&mut self) {
        let Some(card) = self.model.card.as_ref() else { return };
        let cmd = card.detail.info.cmd.trim().to_string();
        let pane = card.detail.info.pane;
        if cmd.is_empty() {
            self.model.set_status("block has no command to rerun");
            return;
        }
        if self.send_to_pane(pane, &cmd) {
            self.close_s3_overlays();
        }
    }

    /// `e`/`f` on the card: ask the external AI provider in a background thread.
    fn start_ai(&mut self, kind: AiKind) {
        let Some(card) = self.model.card.as_ref() else { return };
        let info = card.detail.info.clone();
        let output = card.detail.output.clone();
        let id = self.model.next_ai_id;
        self.model.next_ai_id += 1;
        let Some(cmd) = provider_cmd() else {
            self.model.ai = Some(AiOverlay::no_provider(id, kind, info));
            return;
        };
        let prompt = ai_prompt(kind, &info, &output);
        self.model.ai = Some(AiOverlay::new(id, kind, info));
        let proxy = self.proxy.clone();
        std::thread::spawn(move || {
            let result = run_ai(&cmd, &prompt, AI_TIMEOUT);
            let _ = proxy.send_event(UserEvent::AiDone { id, result });
        });
    }

    fn on_ai_done(&mut self, id: u64, result: Result<String, String>) {
        let Some(ai) = self.model.ai.as_mut() else { return };
        if ai.id != id {
            return;
        }
        match result {
            Ok(text) => {
                if text.trim().is_empty() {
                    ai.state =
                        AiState::Error { message: "AI provider returned empty output".into() };
                } else if ai.kind == AiKind::Fix && first_nonempty_line(&text).is_none() {
                    ai.state = AiState::Error { message: "AI returned no command".into() };
                } else {
                    ai.offset = 0;
                    ai.state = AiState::Done { text };
                }
            }
            Err(e) => ai.state = AiState::Error { message: e },
        }
        if let Some(st) = &self.win {
            st.window.request_redraw();
        }
    }

    /// `Enter` in the blocks list: `block.get` -> read-only block card.
    fn open_card(&mut self, id: &str) {
        let res = match &self.client {
            Some(c) => c.block_get(id),
            None => Err(std::io::Error::new(
                std::io::ErrorKind::Other,
                "daemon unavailable (no connection)",
            )),
        };
        match res {
            Ok(d) => self.model.card = Some(BlockCard::new(d)),
            Err(e) => {
                if let Some(ov) = self.model.blocks.as_mut() {
                    ov.set_error(format!("block.get {id}: {e}"));
                }
            }
        }
    }

    /// Keys while the blocks journal overlay is active. S8: `/` (or typing a
    /// non-navigation character) starts a substring filter over cmd/id; in
    /// filter input printable keys edit it, Backspace deletes, Esc clears the
    /// filter (overlay stays open), Enter opens the selected block as before.
    fn blocks_key(&mut self, event: &winit::event::KeyEvent) -> bool {
        if self.model.blocks.is_none() {
            return false;
        }
        let mut open_id: Option<String> = None;
        let mut close = false;
        if let Some(ov) = self.model.blocks.as_mut() {
            let filtering = ov.filter_input;
            match &event.logical_key {
                Key::Named(NamedKey::Escape) => {
                    if ov.filter_input || !ov.filter.is_empty() {
                        ov.clear_filter();
                    } else {
                        close = true;
                    }
                }
                _ if filtering => match &event.logical_key {
                    Key::Named(NamedKey::Backspace) => ov.filter_backspace(),
                    Key::Named(NamedKey::Enter) => {
                        open_id = ov.selected_block().map(|b| b.id.clone());
                        ov.filter_input = false;
                    }
                    Key::Named(NamedKey::ArrowDown) => ov.move_selection(1),
                    Key::Named(NamedKey::ArrowUp) => ov.move_selection(-1),
                    Key::Named(NamedKey::PageDown) => {
                        ov.move_selection(BLOCKS_MAX_VISIBLE as i32)
                    }
                    Key::Named(NamedKey::PageUp) => {
                        ov.move_selection(-(BLOCKS_MAX_VISIBLE as i32))
                    }
                    Key::Named(NamedKey::Space) => ov.filter_typed(' '),
                    _ => {
                        let text = event
                            .text
                            .as_ref()
                            .map(|s| s.to_string())
                            .or_else(|| match &event.logical_key {
                                Key::Character(s) => Some(s.to_string()),
                                _ => None,
                            });
                        if let Some(t) = text {
                            for ch in t.chars() {
                                ov.filter_typed(ch);
                            }
                        }
                    }
                },
                Key::Character(s) if s == "q" => close = true,
                Key::Named(NamedKey::ArrowDown) => ov.move_selection(1),
                Key::Named(NamedKey::ArrowUp) => ov.move_selection(-1),
                Key::Named(NamedKey::PageDown) => ov.move_selection(BLOCKS_MAX_VISIBLE as i32),
                Key::Named(NamedKey::PageUp) => ov.move_selection(-(BLOCKS_MAX_VISIBLE as i32)),
                Key::Character(s) if s == "/" => ov.start_filter(),
                Key::Character(s) if s == "j" => ov.move_selection(1),
                Key::Character(s) if s == "k" => ov.move_selection(-1),
                Key::Character(s) if s == "g" => ov.to_top(),
                Key::Character(s) if s == "G" => ov.to_bottom(),
                Key::Named(NamedKey::Enter) => {
                    open_id = ov.selected_block().map(|b| b.id.clone());
                }
                Key::Character(s) if !s.is_empty() => {
                    // S8: "or start typing" — non-navigation chars open the
                    // filter and become its first characters.
                    ov.start_filter();
                    for ch in s.chars() {
                        ov.filter_typed(ch);
                    }
                }
                _ => {}
            }
        }
        if close {
            self.model.blocks = None;
            return true;
        }
        if let Some(id) = open_id {
            self.open_card(&id);
        }
        true
    }

    /// Keys while the block card is active.
    fn card_key(&mut self, event: &winit::event::KeyEvent) -> bool {
        if self.model.card.is_none() {
            return false;
        }
        let mut action = 0u8;
        let mut close = false;
        if let Some(card) = self.model.card.as_mut() {
            match &event.logical_key {
                Key::Named(NamedKey::Escape) => close = true,
                Key::Named(NamedKey::ArrowUp) => card.scroll(-1),
                Key::Named(NamedKey::ArrowDown) => card.scroll(1),
                Key::Named(NamedKey::PageUp) => card.page(-1),
                Key::Named(NamedKey::PageDown) => card.page(1),
                Key::Character(s) if s == "k" => card.scroll(-1),
                Key::Character(s) if s == "j" => card.scroll(1),
                Key::Character(s) if s == "g" => card.to_top(),
                Key::Character(s) if s == "G" => card.to_bottom(),
                Key::Character(s) if s == "r" => action = 1,
                Key::Character(s) if s == "e" => action = 2,
                Key::Character(s) if s == "f" => action = 3,
                _ => {}
            }
        }
        if close {
            self.model.card = None;
            return true;
        }
        match action {
            1 => self.rerun_card(),
            2 => self.start_ai(AiKind::Explain),
            3 => self.start_ai(AiKind::Fix),
            _ => {}
        }
        true
    }

    /// Keys while the AI answer/thinking overlay is active.
    fn ai_key(&mut self, event: &winit::event::KeyEvent) -> bool {
        if self.model.ai.is_none() {
            return false;
        }
        let mut close = false;
        let mut exec: Option<(u32, String)> = None;
        {
            let Some(ai) = self.model.ai.as_mut() else { return false };
            let done = matches!(ai.state, AiState::Done { .. });
            if matches!(event.logical_key, Key::Named(NamedKey::Escape)) {
                close = true;
            } else if done {
                match &event.logical_key {
                    Key::Named(NamedKey::ArrowUp) => ai.scroll(-1),
                    Key::Named(NamedKey::ArrowDown) => ai.scroll(1),
                    Key::Named(NamedKey::PageUp) => ai.page(-1),
                    Key::Named(NamedKey::PageDown) => ai.page(1),
                    Key::Character(s) if s == "k" => ai.scroll(-1),
                    Key::Character(s) if s == "j" => ai.scroll(1),
                    Key::Character(s) if s == "g" => ai.to_top(),
                    Key::Character(s) if s == "G" => ai.to_bottom(),
                    Key::Named(NamedKey::Enter) if ai.kind == AiKind::Fix => {
                        if let Some(cmd) = ai.fix_command() {
                            exec = Some((ai.block.pane, cmd));
                        }
                    }
                    _ => {}
                }
            }
        }
        if let Some((pane, cmd)) = exec {
            if self.send_to_pane(pane, &cmd) {
                self.close_s3_overlays();
            }
            return true;
        }
        if close {
            self.model.ai = None;
        }
        true
    }

    /// Keys while the copy/scroll view is active (never reach the PTY).
    /// `Esc` clears an active selection first, then exits; `y` and
    /// `Ctrl+Shift+C` copy the selection to the system clipboard.
    fn scroll_key(&mut self, logical: &Key, ctrl: bool, shift: bool) -> bool {
        let mut exit = false;
        let mut copy_text: Option<String> = None;
        let mut empty_copy = false;
        {
            let Some(cv) = self.model.scroll.as_mut() else { return false };
            match logical {
                Key::Named(NamedKey::ArrowUp) => cv.scroll(-1),
                Key::Named(NamedKey::ArrowDown) => cv.scroll(1),
                Key::Named(NamedKey::PageUp) => cv.page(-1),
                Key::Named(NamedKey::PageDown) => cv.page(1),
                Key::Named(NamedKey::Escape) => {
                    if cv.selection.is_some() {
                        cv.clear_selection();
                    } else {
                        exit = true;
                    }
                }
                Key::Named(NamedKey::Enter) => exit = true,
                Key::Character(s) if s == "k" => cv.scroll(-1),
                Key::Character(s) if s == "j" => cv.scroll(1),
                // winit may report Shift+g as Character("g") with shift set.
                Key::Character(s) if s == "G" || (shift && s.eq_ignore_ascii_case("g")) => {
                    cv.to_bottom()
                }
                Key::Character(s) if s == "g" && !shift => cv.to_top(),
                Key::Character(s) if s == "q" => exit = true,
                Key::Character(s) if s == "y" || (shift && s == "Y") => {
                    let t = cv.selected_text();
                    if t.is_empty() {
                        empty_copy = true;
                    } else {
                        copy_text = Some(t);
                    }
                }
                Key::Character(s)
                    if ctrl && shift && (s == "c" || s == "C") =>
                {
                    let t = cv.selected_text();
                    if t.is_empty() {
                        empty_copy = true;
                    } else {
                        copy_text = Some(t);
                    }
                }
                _ => {}
            }
        }
        if empty_copy {
            self.model.set_status("copy: no selection (drag to select)");
        }
        if let Some(text) = copy_text {
            match crate::clipboard::copy_to_clipboard(&text) {
                Ok(tool) => self.model.set_status(format!(
                    "copied {} chars via {}",
                    text.chars().count(),
                    tool
                )),
                Err(e) => self.model.set_status(e),
            }
        }
        if exit {
            self.model.scroll = None;
        }
        true
    }

    /// Keys while the `/` search overlay is open (never reach the PTY).
    fn search_key(&mut self, event: &winit::event::KeyEvent) -> bool {
        let Some(input) = self.model.search.as_ref().map(|o| o.input) else { return false };
        if input {
            match &event.logical_key {
                Key::Named(NamedKey::Backspace) => {
                    if let Some(ov) = self.model.search.as_mut() {
                        ov.backspace();
                    }
                }
                Key::Named(NamedKey::Enter) => self.submit_search(),
                Key::Named(NamedKey::Escape) => self.model.search = None,
                _ => {
                    let text = event.text.as_ref().map(|s| s.to_string()).or_else(|| match &event.logical_key {
                        Key::Character(s) => Some(s.to_string()),
                        Key::Named(NamedKey::Space) => Some(" ".to_string()),
                        _ => None,
                    });
                    if let Some(t) = text {
                        if let Some(ov) = self.model.search.as_mut() {
                            for ch in t.chars() {
                                if !ch.is_control() {
                                    ov.typed(ch);
                                }
                            }
                        }
                    }
                }
            }
            return true;
        }
        // Results list: j/k/arrows select, Enter jumps, Esc closes.
        let mut jump: Option<SearchMatch> = None;
        match &event.logical_key {
            Key::Named(NamedKey::Escape) => self.model.search = None,
            Key::Named(NamedKey::ArrowDown) => {
                if let Some(ov) = self.model.search.as_mut() {
                    ov.move_selection(1);
                }
            }
            Key::Named(NamedKey::ArrowUp) => {
                if let Some(ov) = self.model.search.as_mut() {
                    ov.move_selection(-1);
                }
            }
            Key::Character(s) if s == "j" => {
                if let Some(ov) = self.model.search.as_mut() {
                    ov.move_selection(1);
                }
            }
            Key::Character(s) if s == "k" => {
                if let Some(ov) = self.model.search.as_mut() {
                    ov.move_selection(-1);
                }
            }
            Key::Named(NamedKey::Enter) => {
                jump = self.model.search.as_ref().and_then(|o| o.selected_match()).cloned();
            }
            _ => {}
        }
        if let Some(m) = jump {
            self.jump_to_match(m);
        }
        true
    }

    fn on_key(&mut self, event_loop: &ActiveEventLoop, event: &winit::event::KeyEvent) {
        let (ctrl, alt, shift) = match &self.win {
            Some(st) => (st.mods.control_key(), st.mods.alt_key(), st.mods.shift_key()),
            None => (false, false, false),
        };
        let focused_term = self
            .model
            .focused()
            .and_then(|id| self.model.frames.get(&id))
            .map(|f| (f.kitty_flags, f.app_cursor_keys));
        if event.state != ElementState::Pressed {
            // Kitty report-event-types (bit1): forward key releases too.
            let modal = self.model.help
                || self.model.ai.is_some()
                || self.model.card.is_some()
                || self.model.blocks.is_some()
                || self.model.scroll.is_some()
                || self.model.search.is_some()
                || self.model.prefix_pending;
            if modal {
                return;
            }
            if let (Some((flags, app_cursor)), Some(fid)) = (focused_term, self.model.focused()) {
                if flags & KITTY_REPORT_EVENTS != 0 {
                    if let Some(bytes) = encode_key_ex(
                        &event.logical_key,
                        None,
                        ctrl,
                        alt,
                        shift,
                        app_cursor,
                        flags,
                        3,
                    ) {
                        if let Some(c) = &self.client {
                            let _ = c.input(fid, &bytes);
                        }
                    }
                }
            }
            return;
        }
        if std::env::var("TADTERM_KEYDBG").map(|v| !v.is_empty()).unwrap_or(false) {
            eprintln!(
                "keydbg: key={:?} text={:?} ctrl={} shift={} kitty={:?} prefix={}",
                event.logical_key,
                event.text,
                ctrl,
                shift,
                focused_term.map(|(f, _)| f),
                self.model.prefix_pending
            );
        }
        let (w, h) = self.window_size();
        if self.model.help {
            self.model.help = false;
            if let Some(st) = &self.win {
                st.window.request_redraw();
            }
            return;
        }
        // Function keys work without the prefix.
        match &event.logical_key {
            Key::Named(NamedKey::F1) => {
                self.model.fit_all(w, h);
                if let Some(st) = &self.win {
                    st.window.request_redraw();
                }
                return;
            }
            Key::Named(NamedKey::F2) => {
                self.model.toggle_present(w, h);
                if let Some(st) = &self.win {
                    st.window.request_redraw();
                }
                return;
            }
            _ => {}
        }
        // S3 modal overlays: AI answer > block card > blocks journal.
        if self.model.ai.is_some() {
            self.ai_key(event);
            if let Some(st) = &self.win {
                st.window.request_redraw();
            }
            return;
        }
        if self.model.card.is_some() {
            self.card_key(event);
            if let Some(st) = &self.win {
                st.window.request_redraw();
            }
            return;
        }
        if self.model.blocks.is_some() {
            self.blocks_key(event);
            if let Some(st) = &self.win {
                st.window.request_redraw();
            }
            return;
        }
        // S2 modal modes: scroll/copy view and search overlay consume keys.
        if self.model.scroll.is_some() {
            self.scroll_key(&event.logical_key, ctrl, shift);
            if let Some(st) = &self.win {
                st.window.request_redraw();
            }
            return;
        }
        if self.model.search.is_some() {
            self.search_key(event);
            if let Some(st) = &self.win {
                st.window.request_redraw();
            }
            return;
        }
        // S5: live-screen selection: `y` / `Ctrl+Shift+C` copy, `Esc` clears.
        if self.model.live_sel.is_some() {
            let is_esc = matches!(event.logical_key, Key::Named(NamedKey::Escape));
            let is_y = !ctrl
                && !alt
                && !shift
                && matches!(&event.logical_key, Key::Character(s) if s == "y");
            let is_copy = ctrl
                && shift
                && matches!(&event.logical_key, Key::Character(s) if s == "c" || s == "C");
            if is_esc {
                self.model.live_sel = None;
                if let Some(st) = &self.win {
                    st.window.request_redraw();
                }
                return;
            }
            if is_y || is_copy {
                self.copy_live_selection();
                if let Some(st) = &self.win {
                    st.window.request_redraw();
                }
                return;
            }
        }
        if self.model.prefix_pending {
            // Pure modifier presses (Shift for `?`, AltGraph for `[` on some
            // layouts) are not the command key: keep the prefix pending.
            if is_modifier_key(&event.logical_key) {
                return;
            }
            self.model.prefix_pending = false;
            self.apply_prefix(prefix_command(&event.logical_key), w, h);
            if let Some(st) = &self.win {
                st.window.request_redraw();
            }
            return;
        }
        if is_prefix_key(&event.logical_key, ctrl) {
            self.model.prefix_pending = true;
            if let Some(st) = &self.win {
                st.window.request_redraw();
            }
            return;
        }
        if let Some(fid) = self.model.focused() {
            let (flags, app_cursor) = focused_term.unwrap_or((0, false));
            let event_type = if event.repeat { 2 } else { 1 };
            if let Some(bytes) = encode_key_ex(
                &event.logical_key,
                event.text.as_deref(),
                ctrl,
                alt,
                shift,
                app_cursor,
                flags,
                event_type,
            ) {
                if let Some(c) = &self.client {
                    let _ = c.input(fid, &bytes);
                }
            }
        }
        let _ = event_loop;
    }

    /// S7: current mouse modifiers (from winit's modifier state).
    fn mouse_mods(&self) -> MouseMods {
        match &self.win {
            Some(st) => MouseMods {
                shift: st.mods.shift_key(),
                alt: st.mods.alt_key(),
                ctrl: st.mods.control_key(),
            },
            None => MouseMods::default(),
        }
    }

    /// S7: `Frame.mouse_mode` bits of `pane` (0 when unknown/off).
    fn pane_mouse_mode(&self, pane: u32) -> u16 {
        self.model.frames.get(&pane).map(|f| f.mouse_mode).unwrap_or(0)
    }

    /// S7: encode and send one mouse-report event for `pane` through the
    /// normal `input` RPC. Inactive tracking modes/events encode to nothing.
    fn send_mouse(&self, pane: u32, kind: MouseEventKind, row: usize, col: usize, mods: MouseMods) {
        let Some(p) = self.model.pane(pane) else { return };
        let rep = MouseReport { kind, mods, row, col, cols: p.cols, rows: p.rows };
        if let Some(bytes) = encode_mouse(self.pane_mouse_mode(pane), &rep) {
            if let Some(c) = &self.client {
                let _ = c.input(pane, &bytes);
            }
        }
    }

    /// S5: pane-local cell under screen pixel `(x, y)` when it is inside the
    /// pane body (not title/edge), `None` outside.
    fn body_cell_at(&self, pane_id: u32, x: f64, y: f64, w: u32, h: u32) -> Option<(usize, usize)> {
        let p = self.model.pane(pane_id)?;
        let view = self.model.view(w, h);
        let body = view.pane_body_rect(p);
        if !body.contains(x as f32, y as f32) {
            return None;
        }
        let cpx = view.cpx().max(1) as i32;
        let cpy = view.cpy().max(1) as i32;
        let col = ((x as i32 - body.x) / cpx).max(0) as usize;
        let row = ((y as i32 - body.y) / cpy).max(0) as usize;
        Some((row, col))
    }

    /// S5: pane-local cell clamped into the pane body (drag may leave it).
    fn live_cell_clamped(
        &self,
        pane_id: u32,
        x: f64,
        y: f64,
        w: u32,
        h: u32,
    ) -> Option<(usize, usize)> {
        let p = self.model.pane(pane_id)?;
        let view = self.model.view(w, h);
        let body = view.pane_body_rect(p);
        let cpx = view.cpx().max(1) as i32;
        let cpy = view.cpy().max(1) as i32;
        let ix = (x as i32 - body.x).clamp(0, (body.w - 1).max(0));
        let iy = (y as i32 - body.y).clamp(0, (body.h - 1).max(0));
        let col = ((ix / cpx) as usize).min(p.cols.saturating_sub(1) as usize);
        let row = ((iy / cpy) as usize).min(p.rows.saturating_sub(1) as usize);
        Some((row, col))
    }

    /// S5: hyperlink cell under the cursor (hover highlight input).
    fn hover_link_at(&self, w: u32, h: u32) -> Option<(u32, usize, usize)> {
        if self.model.drag.is_some()
            || self.model.scroll.is_some()
            || self.model.search.is_some()
            || self.model.ai.is_some()
            || self.model.card.is_some()
            || self.model.blocks.is_some()
            || self.model.help
        {
            return None;
        }
        let (cx, cy) = self.model.cursor;
        let view = self.model.view(w, h);
        let panes = effective_panes(&self.model.world, self.model.preview);
        let Hit::Body(id) = hit_test(&view, &panes, self.model.world.focus, cx as f32, cy as f32)
        else {
            return None;
        };
        let (row, col) = self.body_cell_at(id, cx, cy, w, h)?;
        let frame = self.model.frames.get(&id)?;
        // S7: when the app requested the mouse, links are not clickable.
        if frame.mouse_mode != 0 {
            return None;
        }
        if crate::links::link_at(frame, row, col).is_some() {
            Some((id, row, col))
        } else {
            None
        }
    }

    /// S5: run the external opener for a hyperlink URI; spawn errors go to the
    /// bottom-left status banner.
    fn open_uri(&mut self, uri: &str) {
        if let Err(e) = crate::links::spawn_open(uri) {
            self.model.set_status(e);
        }
    }

    /// S5: copy the live-screen selection from the pane's current frame.
    fn copy_live_selection(&mut self) {
        let Some(sel) = self.model.live_sel else { return };
        let Some(frame) = self.model.frames.get(&sel.pane) else {
            self.model.set_status("copy: no frame for pane");
            return;
        };
        let text = sel.selected_text(frame);
        if text.is_empty() {
            self.model.set_status("copy: empty selection");
            return;
        }
        match crate::clipboard::copy_to_clipboard(&text) {
            Ok(tool) => self.model.set_status(format!(
                "copied {} chars via {}",
                text.chars().count(),
                tool
            )),
            Err(e) => self.model.set_status(e),
        }
    }

    /// Viewport cell `(row, col)` of the scroll view under screen pixel
    /// `(x, y)`. With `clamp`, positions outside the pane body snap to the
    /// nearest cell (used while dragging); otherwise returns `None`.
    fn scroll_cell_at(
        &self,
        x: f64,
        y: f64,
        w: u32,
        h: u32,
        clamp: bool,
    ) -> Option<(usize, usize)> {
        let cv = self.model.scroll.as_ref()?;
        let p = self.model.world.panes.iter().find(|p| p.id == cv.pane)?;
        let view = self.model.view(w, h);
        let body = view.pane_body_rect(p);
        let cpx = view.cpx().max(1) as i32;
        let cpy = view.cpy().max(1) as i32;
        let ix = x as i32 - body.x;
        let iy = y as i32 - body.y;
        if !clamp && (ix < 0 || iy < 0 || ix >= body.w || iy >= body.h) {
            return None;
        }
        let ix = ix.clamp(0, (body.w - 1).max(0));
        let iy = iy.clamp(0, (body.h - 1).max(0));
        let col = ((ix / cpx) as usize).min(cv.cols.saturating_sub(1) as usize);
        let row = ((iy / cpy) as usize).min(cv.rows.saturating_sub(1) as usize);
        Some((row, col))
    }

    fn scroll_press(&mut self, x: f64, y: f64, w: u32, h: u32) {
        if let Some((row, col)) = self.scroll_cell_at(x, y, w, h, false) {
            if let Some(cv) = self.model.scroll.as_mut() {
                cv.begin_selection(row, col);
            }
            self.model.drag = Some(Drag {
                kind: DragKind::Select,
                start_px: (x, y),
                start_cam: self.model.camera,
            });
        } else if let Some(cv) = self.model.scroll.as_mut() {
            cv.clear_selection();
        }
    }

    fn on_mouse_press(&mut self, w: u32, h: u32, button: TMouseButton) {
        if self.model.help {
            self.model.help = false;
            return;
        }
        // S3 overlays are modal: clicks must not reach panes/canvas underneath.
        if self.model.ai.is_some() || self.model.card.is_some() || self.model.blocks.is_some() {
            return;
        }
        let (cx, cy) = self.model.cursor;
        // S4: in the scroll/copy view a drag inside the pane body selects text.
        if self.model.scroll.is_some() {
            if button == TMouseButton::Left {
                self.scroll_press(cx, cy, w, h);
            }
            return;
        }
        let view = self.model.view(w, h);
        let panes = effective_panes(&self.model.world, self.model.preview);
        let hit = hit_test(&view, &panes, self.model.world.focus, cx as f32, cy as f32);
        let mods = self.mouse_mods();
        if std::env::var("TADTERM_KEYDBG").map(|v| !v.is_empty()).unwrap_or(false) {
            eprintln!("mousedbg: press at {:.1},{:.1} hit={:?} cpx={} cpy={} cam={:?}", cx, cy, hit, view.cpx(), view.cpy(), view.cam);
        }
        // S5: a click outside the live-screen selection clears it.
        if let Some(sel) = self.model.live_sel {
            let inside = match hit {
                Hit::Body(id) if id == sel.pane => self
                    .body_cell_at(id, cx, cy, w, h)
                    .map(|(r, c)| sel.contains(r, c))
                    .unwrap_or(false),
                _ => false,
            };
            if !inside {
                self.model.live_sel = None;
            }
        }
        let now = Instant::now();
        // Non-left buttons are only handled by app mouse reporting (below);
        // elsewhere the client keeps its S5 left-button-only gestures.
        if button != TMouseButton::Left && !matches!(hit, Hit::Body(_)) {
            return;
        }
        match hit {
            Hit::Hud => {}
            Hit::Minimap => {
                let mm = minimap_rect(w, h);
                let map = minimap_map(&panes, mm);
                self.model.camera = map.click_camera(
                    cx as f32,
                    cy as f32,
                    w,
                    h,
                    self.model.base_cw,
                    self.model.base_ch,
                    self.model.camera.zoom,
                );
                self.model.mark_camera_dirty();
            }
            Hit::Title(id) => {
                if let Some(c) = &self.client {
                    if self.model.world.focus != Some(id) {
                        let _ = c.focus(id);
                    }
                }
                self.model.focus_pane_local(id);
                if let Some(p) = self.model.pane(id).cloned() {
                    self.model.drag = Some(Drag {
                        kind: DragKind::Move { pane: id, ox: p.x, oy: p.y, cols: p.cols, rows: p.rows },
                        start_px: (cx, cy),
                        start_cam: self.model.camera,
                    });
                    self.model.preview =
                        Some(PanePreview { pane: id, x: p.x, y: p.y, cols: p.cols, rows: p.rows });
                }
            }
            Hit::Body(id) => {
                // S7: if this pane's app enabled mouse reporting, plain
                // gestures go to the PTY; Alt/Shift overrides for local select.
                let mode = self.pane_mouse_mode(id);
                let route = route_mouse(mode, mods.shift, mods.alt);
                if route == MouseRoute::App {
                    if self.model.world.focus != Some(id) {
                        if let Some(c) = &self.client {
                            let _ = c.focus(id);
                        }
                    }
                    self.model.focus_pane_local(id);
                    if let Some((row, col)) = self.body_cell_at(id, cx, cy, w, h) {
                        self.send_mouse(id, MouseEventKind::Press(button), row, col, mods);
                        self.model.drag = Some(Drag {
                            kind: DragKind::AppMouse {
                                pane: id,
                                button,
                                last_row: row,
                                last_col: col,
                            },
                            start_px: (cx, cy),
                            start_cam: self.model.camera,
                        });
                    }
                    return;
                }
                if button != TMouseButton::Left {
                    return;
                }
                if self.model.world.focus != Some(id) {
                    if let Some(c) = &self.client {
                        let _ = c.focus(id);
                    }
                    self.model.focus_pane_local(id);
                } else {
                    self.model.focus_pane_local(id);
                }
                // S5: press on the live screen may become a drag selection or,
                // without drag, a link click (decided on release). S7: under
                // mouse mode with Alt/Shift this is a local selection and the
                // release never opens links.
                if !view.is_overview() && self.model.frames.contains_key(&id) {
                    if let Some((row, col)) = self.body_cell_at(id, cx, cy, w, h) {
                        self.model.drag = Some(Drag {
                            kind: DragKind::LiveSelect {
                                pane: id,
                                row,
                                col,
                                allow_link: mode == 0,
                            },
                            start_px: (cx, cy),
                            start_cam: self.model.camera,
                        });
                    }
                }
            }
            Hit::EdgeRight(id) | Hit::EdgeBottom(id) | Hit::Corner(id) => {
                if let Some(c) = &self.client {
                    if self.model.world.focus != Some(id) {
                        let _ = c.focus(id);
                    }
                }
                self.model.focus_pane_local(id);
                if let Some(p) = self.model.pane(id).cloned() {
                    self.model.drag = Some(Drag {
                        kind: DragKind::Resize {
                            pane: id,
                            ox: p.x,
                            oy: p.y,
                            ocols: p.cols,
                            orows: p.rows,
                        },
                        start_px: (cx, cy),
                        start_cam: self.model.camera,
                    });
                    self.model.preview =
                        Some(PanePreview { pane: id, x: p.x, y: p.y, cols: p.cols, rows: p.rows });
                }
            }
            Hit::Empty => {
                let dbl = match self.model.last_click {
                    Some((t, x, y)) => {
                        now.duration_since(t) <= DOUBLE_CLICK
                            && (x - cx).abs() < 8.0
                            && (y - cy).abs() < 8.0
                    }
                    None => false,
                };
                if dbl {
                    self.model.last_click = None;
                    self.model.drag = None;
                    self.model.preview = None;
                    self.model.fit_all(w, h);
                } else {
                    self.model.last_click = Some((now, cx, cy));
                    self.model.drag = Some(Drag {
                        kind: DragKind::Pan,
                        start_px: (cx, cy),
                        start_cam: self.model.camera,
                    });
                }
            }
        }
    }

    fn on_mouse_release(&mut self, button: TMouseButton) {
        let Some(drag) = self.model.drag.take() else { return; };
        // S7: app mouse drags carry their own button; other gestures are
        // left-button only (non-left releases are ignored without cancelling).
        if let DragKind::AppMouse { pane, button: held, .. } = drag.kind {
            if held == button {
                let (cx, cy) = self.model.cursor;
                let (w, h) = self.window_size();
                let mods = self.mouse_mods();
                if let Some((row, col)) = self.live_cell_clamped(pane, cx, cy, w, h) {
                    self.send_mouse(pane, MouseEventKind::Release(held), row, col, mods);
                }
                self.model.preview = None;
                if let Some(st) = &self.win {
                    st.window.request_redraw();
                }
            } else {
                self.model.drag = Some(drag);
            }
            return;
        }
        if button != TMouseButton::Left {
            self.model.drag = Some(drag);
            return;
        }
        match drag.kind {
            DragKind::Move { pane, .. } => {
                if std::env::var("TADTERM_KEYDBG").map(|v| !v.is_empty()).unwrap_or(false) {
                    eprintln!("mousedbg: release move pane={} preview={:?}", pane, self.model.preview);
                }
                if let Some(pv) = self.model.preview.take() {
                    if let Some(c) = &self.client {
                        let _ = c.move_pane(pane, pv.x, pv.y);
                    }
                }
            }
            DragKind::Resize { pane, .. } => {
                if std::env::var("TADTERM_KEYDBG").map(|v| !v.is_empty()).unwrap_or(false) {
                    eprintln!("mousedbg: release resize pane={} preview={:?}", pane, self.model.preview);
                }
                if let Some(pv) = self.model.preview.take() {
                    if let Some(c) = &self.client {
                        let _ = c.set_geometry(pane, pv.x, pv.y, pv.cols, pv.rows);
                    }
                }
            }
            DragKind::Select => {
                if std::env::var("TADTERM_KEYDBG").map(|v| !v.is_empty()).unwrap_or(false) {
                    eprintln!("mousedbg: release select");
                }
            }
            DragKind::LiveSelect { pane, row, col, allow_link } => {
                let (sx, sy) = drag.start_px;
                let (cx, cy) = self.model.cursor;
                let moved = (cx - sx).abs() > 3.0 || (cy - sy).abs() > 3.0;
                if !moved && allow_link {
                    // S5: click without drag on a hyperlink cell opens its URI.
                    let uri = self
                        .model
                        .frames
                        .get(&pane)
                        .and_then(|f| crate::links::link_at(f, row, col))
                        .map(|s| s.to_string());
                    if let Some(uri) = uri {
                        self.open_uri(&uri);
                    }
                }
            }
            DragKind::AppMouse { .. } => {}
            DragKind::Pan => {
                if std::env::var("TADTERM_KEYDBG").map(|v| !v.is_empty()).unwrap_or(false) {
                    eprintln!("mousedbg: release pan");
                }
                // End of gesture: flush the camera immediately.
                self.model.camera_dirty_at = None;
                if let Some(c) = &self.client {
                    let _ = c.camera_set(
                        self.model.camera.x,
                        self.model.camera.y,
                        self.model.camera.zoom,
                    );
                }
            }
        }
        self.model.preview = None;
        if let Some(st) = &self.win {
            st.window.request_redraw();
        }
    }

    fn on_cursor_moved(&mut self, x: f64, y: f64) {
        self.model.cursor = (x, y);
        let (w, h) = self.window_size();
        // S5: update the hovered hyperlink cell; redraw only when it changes.
        let hv = self.hover_link_at(w, h);
        if hv != self.model.hover_link {
            self.model.hover_link = hv;
            if let Some(st) = &self.win {
                st.window.request_redraw();
            }
        }
        // S7: motion while an app mouse grab is active (1002/1003), or hover
        // motion over the focused pane body when 1003 any-motion is enabled.
        let mods = self.mouse_mods();
        if let Some(drag) = self.model.drag {
            if let DragKind::AppMouse { pane, button, last_row, last_col } = drag.kind {
                if let Some((r, c)) = self.live_cell_clamped(pane, x, y, w, h) {
                    if (r, c) != (last_row, last_col) {
                        self.send_mouse(pane, MouseEventKind::Motion(Some(button)), r, c, mods);
                        if let Some(d) = self.model.drag.as_mut() {
                            if let DragKind::AppMouse { last_row: lr, last_col: lc, .. } = &mut d.kind {
                                *lr = r;
                                *lc = c;
                            }
                        }
                    }
                }
                if let Some(st) = &self.win {
                    st.window.request_redraw();
                }
                return;
            }
        } else if !self.model.help
            && self.model.scroll.is_none()
            && self.model.search.is_none()
            && self.model.ai.is_none()
            && self.model.card.is_none()
            && self.model.blocks.is_none()
        {
            let view = self.model.view(w, h);
            let panes = effective_panes(&self.model.world, self.model.preview);
            let mut hover_cell = None;
            if let Hit::Body(id) = hit_test(&view, &panes, self.model.world.focus, x as f32, y as f32) {
                if self.model.world.focus == Some(id) {
                    let mode = self.pane_mouse_mode(id);
                    if route_mouse(mode, mods.shift, mods.alt) == MouseRoute::App {
                        if let Some((r, c)) = self.body_cell_at(id, x, y, w, h) {
                            if self.model.hover_mouse_cell != Some((id, r, c)) {
                                self.send_mouse(id, MouseEventKind::Motion(None), r, c, mods);
                                hover_cell = Some((id, r, c));
                            } else {
                                hover_cell = Some((id, r, c));
                            }
                        }
                    }
                }
            }
            self.model.hover_mouse_cell = hover_cell;
        }
        let Some(drag) = self.model.drag else { return; };
        let (start_x, start_y) = drag.start_px;
        let view = self.model.view(w, h);
        let cpx = view.cpx() as f64;
        let cpy = view.cpy() as f64;
        let dx = (x - start_x) / cpx;
        let dy = (y - start_y) / cpy;
        if std::env::var("TADTERM_KEYDBG").map(|v| !v.is_empty()).unwrap_or(false) {
            let k = match drag.kind {
                DragKind::Move { .. } => "move",
                DragKind::Resize { .. } => "resize",
                DragKind::Pan => "pan",
                DragKind::Select => "select",
                DragKind::LiveSelect { .. } => "live-select",
                DragKind::AppMouse { .. } => "app-mouse",
            };
            eprintln!("mousedbg: move x={:.1} y={:.1} start=({:.1},{:.1}) dx={:.2} dy={:.2} kind={}", x, y, start_x, start_y, dx, dy, k);
        }
        match &drag.kind {
            DragKind::Move { pane, ox, oy, cols, rows } => {
                let nx = *ox + dx.round() as i32;
                let ny = *oy + dy.round() as i32;
                self.model.preview =
                    Some(PanePreview { pane: *pane, x: nx, y: ny, cols: *cols, rows: *rows });
            }
            DragKind::Resize { pane, ox, oy, ocols, orows } => {
                // ...
                let nc = (*ocols as f64 + dx).round() as i32;
                let nr = (*orows as f64 + dy).round() as i32;
                let cols = nc.max(MIN_COLS as i32).min(u16::MAX as i32) as u16;
                let rows = nr.max(MIN_ROWS as i32).min(u16::MAX as i32) as u16;
                self.model.preview =
                    Some(PanePreview { pane: *pane, x: *ox, y: *oy, cols, rows });
            }
            DragKind::Pan => {
                self.model.camera.x = drag.start_cam.x - dx as f32;
                self.model.camera.y = drag.start_cam.y - dy as f32;
                self.model.camera.zoom = drag.start_cam.zoom;
                self.model.mark_camera_dirty();
            }
            DragKind::Select => {
                if let Some((row, col)) = self.scroll_cell_at(x, y, w, h, true) {
                    if let Some(cv) = self.model.scroll.as_mut() {
                        cv.update_selection(row, col);
                    }
                }
            }
            DragKind::LiveSelect { pane, row, col, .. } => {
                // S5: past a small drag threshold, select a rectangle on the
                // pane's live screen; below it the gesture stays a click.
                if (x - start_x).abs() > 3.0 || (y - start_y).abs() > 3.0 {
                    if let Some((r, c)) = self.live_cell_clamped(*pane, x, y, w, h) {
                        let same = self
                            .model
                            .live_sel
                            .map(|s| s.pane == *pane)
                            .unwrap_or(false);
                        if same {
                            if let Some(sel) = self.model.live_sel.as_mut() {
                                sel.update(r, c);
                            }
                        } else {
                            self.model.live_sel = Some(LiveSelection {
                                pane: *pane,
                                anchor: (*row, *col),
                                head: (r, c),
                            });
                        }
                    }
                }
            }
            DragKind::AppMouse { .. } => {}
        }
        if let Some(st) = &self.win {
            st.window.request_redraw();
        }
    }

    fn on_wheel(&mut self, delta: MouseScrollDelta) {
        let (w, h) = self.window_size();
        let dy: f32 = match delta {
            MouseScrollDelta::LineDelta(_, y) => y,
            MouseScrollDelta::PixelDelta(p) => (p.y / 40.0) as f32,
        };
        if dy.abs() < f32::EPSILON {
            return;
        }
        // S3 overlays consume the wheel: scroll AI/card, move blocks selection.
        if let Some(ai) = self.model.ai.as_mut() {
            if matches!(ai.state, AiState::Done { .. }) {
                ai.scroll(-(dy * 3.0).round() as i32);
                if let Some(st) = &self.win {
                    st.window.request_redraw();
                }
                return;
            }
        }
        if let Some(card) = self.model.card.as_mut() {
            card.scroll(-(dy * 3.0).round() as i32);
            if let Some(st) = &self.win {
                st.window.request_redraw();
            }
            return;
        }
        if let Some(bl) = self.model.blocks.as_mut() {
            bl.move_selection(-(dy.round() as i32));
            if let Some(st) = &self.win {
                st.window.request_redraw();
            }
            return;
        }
        // S2: wheel scrolls the copy view / moves the search results selection.
        if let Some(ov) = self.model.search.as_mut() {
            if !ov.input && !ov.matches().is_empty() {
                ov.move_selection(-(dy.round() as i32));
                if let Some(st) = &self.win {
                    st.window.request_redraw();
                }
                return;
            }
        }
        if let Some(cv) = self.model.scroll.as_mut() {
            cv.scroll(-(dy * 3.0).round() as i32);
            if let Some(st) = &self.win {
                st.window.request_redraw();
            }
            return;
        }
        // S7: wheel over the body of a pane whose app enabled mouse reporting
        // goes to the PTY as wheel reports (never pans/zooms the canvas).
        {
            let (cx, cy) = self.model.cursor;
            let view = self.model.view(w, h);
            let panes = effective_panes(&self.model.world, self.model.preview);
            if let Hit::Body(id) =
                hit_test(&view, &panes, self.model.world.focus, cx as f32, cy as f32)
            {
                if self.pane_mouse_mode(id) != 0 {
                    let mods = self.mouse_mods();
                    if let Some((row, col)) = self.body_cell_at(id, cx, cy, w, h) {
                        let kind = if dy > 0.0 {
                            MouseEventKind::WheelUp
                        } else {
                            MouseEventKind::WheelDown
                        };
                        let n = dy.abs().round().max(1.0).min(10.0) as usize;
                        for _ in 0..n {
                            self.send_mouse(id, kind, row, col, mods);
                        }
                        if let Some(st) = &self.win {
                            st.window.request_redraw();
                        }
                        return;
                    }
                }
            }
        }
        let (ctrl, shift) = self
            .win
            .as_ref()
            .map(|st| (st.mods.control_key(), st.mods.shift_key()))
            .unwrap_or((false, false));
        if ctrl {
            let dir = if dy > 0.0 { 1 } else { -1 };
            let z = next_zoom_step(self.model.camera.zoom, dir);
            let (cx, cy) = self.model.cursor;
            self.model.zoom_to(w, h, z, Some((cx as f32, cy as f32)));
        } else if shift {
            self.model.camera.x -= dy * 3.0;
            self.model.mark_camera_dirty();
        } else {
            self.model.camera.y -= dy * 3.0;
            self.model.mark_camera_dirty();
        }
        if let Some(st) = &self.win {
            st.window.request_redraw();
        }
    }
}

impl ApplicationHandler<UserEvent> for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.win.is_some() {
            return;
        }
        let attrs = Window::default_attributes()
            .with_title(self.model.title.clone())
            .with_inner_size(LogicalSize::new(1200.0, 800.0));
        let window = match event_loop.create_window(attrs) {
            Ok(w) => Rc::new(w),
            Err(e) => {
                eprintln!("tadterm: cannot create window: {}", e);
                event_loop.exit();
                return;
            }
        };
        let context = match softbuffer::Context::new(window.clone()) {
            Ok(c) => c,
            Err(e) => {
                eprintln!("tadterm: softbuffer context failed: {}", e);
                event_loop.exit();
                return;
            }
        };
        let mut surface = match softbuffer::Surface::new(&context, window.clone()) {
            Ok(s) => s,
            Err(e) => {
                eprintln!("tadterm: softbuffer surface failed: {}", e);
                event_loop.exit();
                return;
            }
        };
        let size = window.inner_size();
        let (fw, fh) = (size.width.max(1), size.height.max(1));
        if let (Some(w), Some(h)) = (NonZeroU32::new(fw), NonZeroU32::new(fh)) {
            let _ = surface.resize(w, h);
        }
        let window_handle = window.clone();
        self.win = Some(WindowState {
            window,
            _context: context,
            surface,
            mods: ModifiersState::empty(),
            surface_size: (fw, fh),
            size: (fw, fh),
        });
        window_handle.request_redraw();
        // S6: enable basic IME (commit/preedit events) for the window.
        window_handle.set_ime_allowed(true);
    }

    fn user_event(&mut self, event_loop: &ActiveEventLoop, event: UserEvent) {
        match event {
            UserEvent::Client(msg) => self.on_msg(event_loop, msg),
            UserEvent::AiDone { id, result } => self.on_ai_done(id, result),
        }
    }

    fn window_event(
        &mut self,
        event_loop: &ActiveEventLoop,
        _window_id: WindowId,
        event: WindowEvent,
    ) {
        match event {
            WindowEvent::CloseRequested => {
                if let Some(c) = &self.client {
                    let _ = c.detach();
                }
                event_loop.exit();
            }
            WindowEvent::Resized(size) => {
                let Some(st) = &mut self.win else { return };
                if size.width == 0 || size.height == 0 {
                    return;
                }
                if let (Some(w), Some(h)) = (NonZeroU32::new(size.width), NonZeroU32::new(size.height)) {
                    if st.surface.resize(w, h).is_ok() {
                        st.surface_size = (size.width, size.height);
                    }
                }
                st.size = (size.width, size.height);
                // Window resize only changes viewport/HUD; pane geometry stays.
                // S6: any on-screen layout change invalidates selection coords.
                self.model.clear_selections();
                st.window.request_redraw();
            }
            WindowEvent::ModifiersChanged(modifiers) => {
                if let Some(st) = &mut self.win {
                    st.mods = modifiers.state();
                }
            }
            WindowEvent::Ime(ime) => {
                let ev = match ime {
                    Ime::Enabled => Some(ImeEvent::Enabled),
                    Ime::Disabled => Some(ImeEvent::Disabled),
                    Ime::Commit(text) => Some(ImeEvent::Commit(text)),
                    Ime::Preedit(text, _) => Some(ImeEvent::Preedit(text)),
                };
                if let Some(ev) = ev {
                    self.on_ime(ev);
                }
            }
            WindowEvent::KeyboardInput { event, .. } => self.on_key(event_loop, &event),
            WindowEvent::CursorMoved { position, .. } => {
                self.on_cursor_moved(position.x, position.y);
            }
            WindowEvent::MouseInput { state, button, .. } => {
                let b = match button {
                    MouseButton::Left => Some(TMouseButton::Left),
                    MouseButton::Middle => Some(TMouseButton::Middle),
                    MouseButton::Right => Some(TMouseButton::Right),
                    _ => None,
                };
                let Some(b) = b else { return };
                let (w, h) = self.window_size();
                match state {
                    ElementState::Pressed => {
                        self.on_mouse_press(w, h, b);
                        if let Some(st) = &self.win {
                            st.window.request_redraw();
                        }
                    }
                    ElementState::Released => self.on_mouse_release(b),
                }
            }
            WindowEvent::MouseWheel { delta, .. } => self.on_wheel(delta),
            WindowEvent::RedrawRequested => self.redraw(),
            _ => {}
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        let now = Instant::now();
        let mut deadline: Option<Instant> = None;
        if let Some(t) = self.model.camera_dirty_at {
            let cam_deadline = t + CAMERA_DEBOUNCE;
            if now >= cam_deadline {
                self.model.camera_dirty_at = None;
                if let Some(c) = &self.client {
                    let _ = c.camera_set(
                        self.model.camera.x,
                        self.model.camera.y,
                        self.model.camera.zoom,
                    );
                }
            } else {
                deadline = Some(cam_deadline);
            }
        }
        // Blinking cursor shapes need periodic redraws.
        let blink_needed = self
            .model
            .focused()
            .and_then(|id| self.model.frames.get(&id))
            .map(|f| f.cursor_visible && crate::render::cursor_shape_blinks(f.cursor_shape))
            .unwrap_or(false);
        if blink_needed {
            let ms = self.blink_start.elapsed().as_millis() as u64;
            let phase = (ms / BLINK_MS) % 2 == 0;
            if phase != self.cache.blink_on {
                if let Some(st) = &self.win {
                    st.window.request_redraw();
                }
            }
            let next_tick =
                self.blink_start + Duration::from_millis((ms / BLINK_MS + 1) * BLINK_MS);
            deadline = Some(match deadline {
                Some(d) => d.min(next_tick),
                None => next_tick,
            });
        }
        match deadline {
            Some(d) => event_loop.set_control_flow(ControlFlow::WaitUntil(d)),
            None => event_loop.set_control_flow(ControlFlow::Wait),
        }
    }
}

/// Run the GUI until the window is closed.
pub fn run_window(start: StartState) -> Result<(), String> {
    let title = start.title.clone();
    let event_loop = EventLoop::<UserEvent>::with_user_event()
        .build()
        .map_err(|e| format!("cannot create event loop: {e}"))?;
    event_loop.set_control_flow(ControlFlow::Wait);
    let proxy = event_loop.create_proxy();
    let mut app = App::new(start, proxy);
    let _ = title;
    event_loop.run_app(&mut app).map_err(|e| format!("event loop error: {e}"))
}
