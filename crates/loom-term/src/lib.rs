//! Terminal widget for Loom.
//!
//! Vendored from `egui_term` 0.1.0 (MIT, Copyright (c) Ilya Shvyryalkin), with
//! the PTY replaced by a pluggable [`TermIo`] so a terminal can show a local
//! process or a remote stream such as a Rex block.

mod backend;
#[cfg(feature = "ui")]
mod bindings;
#[cfg(feature = "ui")]
mod font;
#[cfg(feature = "ui")]
mod paste;
mod pty;
pub mod snapshot;
mod theme;
mod types;
#[cfg(feature = "ui")]
mod view;

pub use backend::{
    BackendCommand, RepaintCallback, TermFeeder, TermIo, TerminalBackend, TerminalMode,
    noop_repaint,
};
#[cfg(feature = "ui")]
pub use bindings::{Binding, BindingAction, InputKind, KeyboardBinding};
#[cfg(feature = "ui")]
pub use font::{FontSettings, TerminalFont};
#[cfg(feature = "ui")]
pub use paste::extract_html_data_image;
pub use pty::{PtyChild, PtyCommand, spawn_pty};
pub use theme::{ColorPalette, TerminalTheme, query_color, set_query_theme};
#[cfg(feature = "ui")]
pub use view::{TerminalView, format_paste_bytes};
