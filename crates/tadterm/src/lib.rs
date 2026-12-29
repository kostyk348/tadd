//! # tadterm
//!
//! Terminal client/viewport for the `tadd` daemon (S1 infinite canvas):
//! * [`font`] — TTF loading, scaled fonts, glyph cache (ab_glyph)
//! * [`render`] — pane frame CPU renderer `Frame` -> `u32` pixels, themes
//! * [`layout`] — camera transform, fit/center, hit test, snap, focus, clusters, minimap
//! * [`canvas`] — pure canvas renderer (panes, overview, HUD, help, minimap)
//! * [`keys`] — key encoding to PTY bytes (legacy + kitty protocol) + tmux-style prefix commands
//! * [`clipboard`] — xclip/wl-copy clipboard copy
//! * [`client`] — Unix-socket JSON-lines client (attach/input/panes/camera)
//! * [`ppm`] — PPM P6 writer (headless screenshots)
//! * [`demo`] — synthetic S1 demo world/frames
//! * [`app`] — winit 0.30 + softbuffer 0.4 window

pub mod app;
pub mod blocks;
pub mod canvas;
pub mod client;
pub mod clipboard;
pub mod copyview;
pub mod demo;
pub mod font;
pub mod ime;
pub mod keys;
pub mod layout;
pub mod links;
pub mod mouse;
pub mod osc52;
pub mod ppm;
pub mod render;
