//! # tadterm
//!
//! Terminal client/viewport for the `tadd` daemon:
//! * [`font`] — TTF loading + glyph rasterization (ab_glyph)
//! * [`render`] — pure CPU renderer `Frame` -> `u32` pixels, themes
//! * [`keys`] — key encoding to PTY bytes (Ctrl, Alt, app-cursor, Unicode)
//! * [`client`] — Unix-socket JSON-lines client (attach/input/resize/detach)
//! * [`ppm`] — PPM P6 writer (headless screenshots)
//! * [`demo`] — synthetic demo frames
//! * [`app`] — winit 0.30 + softbuffer 0.4 window

pub mod app;
pub mod client;
pub mod demo;
pub mod font;
pub mod keys;
pub mod ppm;
pub mod render;
