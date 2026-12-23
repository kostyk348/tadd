//! winit 0.30 application: window + softbuffer surface + CPU renderer.

use std::num::NonZeroU32;
use std::rc::Rc;
use std::sync::mpsc::Receiver;

use winit::application::ApplicationHandler;
use winit::dpi::LogicalSize;
use winit::event::{ElementState, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy};
use winit::keyboard::ModifiersState;
use winit::window::{Window, WindowId};

use tadd_proto::Frame;

use crate::client::{ClientHandle, ClientMsg};
use crate::font::Font;
use crate::keys::encode_key;
use crate::render::{render_frame, Theme};

pub enum UserEvent {
    Client(ClientMsg),
}

struct WindowState {
    window: Rc<Window>,
    _context: softbuffer::Context<Rc<Window>>,
    surface: softbuffer::Surface<Rc<Window>, Rc<Window>>,
    frame: Frame,
    /// Grid size requested by the window geometry (may differ from frame dims
    /// until the daemon answers a resize with a new frame).
    cols: u16,
    rows: u16,
    mods: ModifiersState,
    surface_size: (u32, u32),
}

pub struct App {
    title: String,
    font: Font,
    theme: Theme,
    client: Option<ClientHandle>,
    pending_frame: Frame,
    win: Option<WindowState>,
}

impl App {
    pub fn new(
        title: String,
        font: Font,
        theme: Theme,
        initial: Frame,
        client: Option<ClientHandle>,
        rx: Option<Receiver<ClientMsg>>,
        proxy: EventLoopProxy<UserEvent>,
    ) -> App {
        if let Some(rx) = rx {
            // Bridge the blocking client channel into the winit event loop.
            std::thread::spawn(move || {
                while let Ok(msg) = rx.recv() {
                    if proxy.send_event(UserEvent::Client(msg)).is_err() {
                        break;
                    }
                }
            });
        }
        App {
            title,
            font,
            theme,
            client,
            pending_frame: initial,
            win: None,
        }
    }

    fn redraw(&mut self) {
        let Some(st) = &mut self.win else { return };
        let size = st.window.inner_size();
        let (fw, fh) = (size.width, size.height);
        if fw == 0 || fh == 0 {
            return;
        }
        if st.surface_size != (fw, fh) {
            let (Some(w), Some(h)) = (NonZeroU32::new(fw), NonZeroU32::new(fh)) else {
                return;
            };
            if st.surface.resize(w, h).is_err() {
                return;
            }
            st.surface_size = (fw, fh);
        }
        let (w, h, pixels) =
            render_frame(&st.frame, &self.font, self.font.cell_w, self.font.cell_h, &self.theme);
        if w == 0 || h == 0 {
            return;
        }
        let Ok(mut buffer) = st.surface.buffer_mut() else {
            return;
        };
        buffer.fill(self.theme.bg);
        let bw = fw.min(w) as usize;
        let bh = fh.min(h) as usize;
        for y in 0..bh {
            let src = y * w as usize;
            let dst = y * fw as usize;
            buffer[dst..dst + bw].copy_from_slice(&pixels[src..src + bw]);
        }
        let _ = buffer.present();
    }

    fn on_msg(&mut self, event_loop: &ActiveEventLoop, msg: ClientMsg) {
        match msg {
            ClientMsg::Frame(f) => {
                if let Some(st) = &mut self.win {
                    st.cols = f.cols;
                    st.rows = f.rows;
                    st.frame = f;
                    st.window.request_redraw();
                } else {
                    self.pending_frame = f;
                }
            }
            ClientMsg::Exit(info) => {
                if let Some(st) = &mut self.win {
                    let base = self.title.split(" [exited").next().unwrap_or(&self.title).to_string();
                    st.window.set_title(&format!("{} [exited {}]", base, info.code));
                    st.window.request_redraw();
                }
            }
            ClientMsg::Bell(_session) => {
                // Bell: nothing visual in v0 (could flash the frame).
            }
            ClientMsg::Disconnected(reason) => {
                if self.client.is_some() {
                    eprintln!("tadterm: daemon connection closed: {}", reason);
                    event_loop.exit();
                }
            }
        }
    }
}

impl ApplicationHandler<UserEvent> for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.win.is_some() {
            return;
        }
        let fw = (self.pending_frame.cols.max(1) as u32) * self.font.cell_w;
        let fh = (self.pending_frame.rows.max(1) as u32) * self.font.cell_h;
        let attrs = Window::default_attributes()
            .with_title(self.title.clone())
            .with_inner_size(LogicalSize::new(fw.max(64) as f64, fh.max(32) as f64));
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
        let frame = std::mem::replace(&mut self.pending_frame, Frame {
            session: String::new(),
            cols: 0,
            rows: 0,
            cursor: [0, 0],
            cursor_visible: false,
            title: String::new(),
            alt: false,
            app_cursor_keys: false,
            bracketed_paste: false,
            seq: 0,
            scrollback_len: 0,
            cells: Vec::new(),
        });
        let cols = frame.cols;
        let rows = frame.rows;
        let window_handle = window.clone();
        self.win = Some(WindowState {
            window,
            _context: context,
            surface,
            frame,
            cols,
            rows,
            mods: ModifiersState::empty(),
            surface_size: (fw, fh),
        });
        window_handle.request_redraw();
    }

    fn user_event(&mut self, event_loop: &ActiveEventLoop, event: UserEvent) {
        match event {
            UserEvent::Client(msg) => self.on_msg(event_loop, msg),
        }
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _window_id: WindowId, event: WindowEvent) {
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
                let cols = (size.width / self.font.cell_w).clamp(1, u16::MAX as u32) as u16;
                let rows = (size.height / self.font.cell_h).clamp(1, u16::MAX as u32) as u16;
                if cols != st.cols || rows != st.rows {
                    st.cols = cols;
                    st.rows = rows;
                    if let Some(c) = &self.client {
                        let _ = c.resize(cols, rows);
                    }
                }
                st.window.request_redraw();
            }
            WindowEvent::ModifiersChanged(modifiers) => {
                if let Some(st) = &mut self.win {
                    st.mods = modifiers.state();
                }
            }
            WindowEvent::KeyboardInput { event, .. } => {
                if event.state != ElementState::Pressed {
                    return;
                }
                if let Some(st) = &self.win {
                    let ctrl = st.mods.control_key();
                    let alt = st.mods.alt_key();
                    let app_cursor = st.frame.app_cursor_keys;
                    let text = event.text.as_deref();
                    if let Some(bytes) =
                        encode_key(&event.logical_key, text, ctrl, alt, app_cursor)
                    {
                        if let Some(c) = &self.client {
                            let _ = c.input(&bytes);
                        }
                    }
                }
            }
            WindowEvent::RedrawRequested => {
                self.redraw();
            }
            _ => {}
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        event_loop.set_control_flow(ControlFlow::Wait);
    }
}

/// Run the GUI until the window is closed.
pub fn run_window(
    title: String,
    font: Font,
    theme: Theme,
    initial: Frame,
    client: Option<ClientHandle>,
    rx: Option<Receiver<ClientMsg>>,
) -> Result<(), String> {
    let event_loop = EventLoop::<UserEvent>::with_user_event()
        .build()
        .map_err(|e| format!("cannot create event loop: {e}"))?;
    event_loop.set_control_flow(ControlFlow::Wait);
    let proxy = event_loop.create_proxy();
    let mut app = App::new(title, font, theme, initial, client, rx, proxy);
    event_loop.run_app(&mut app).map_err(|e| format!("event loop error: {e}"))
}
