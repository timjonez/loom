//! Terminal widget for Loom.
//!
//! Vendored from `egui_term` 0.1.0 (MIT, Copyright (c) Ilya Shvyryalkin), with
//! the PTY replaced by a pluggable [`TermIo`] so a terminal can show a local
//! process or a remote stream such as a Rex block.

mod backend;
mod bindings;
mod font;
mod paste;
mod pty;
pub mod snapshot;
mod theme;
mod types;
mod view;

pub use backend::{BackendCommand, TermFeeder, TermIo, TerminalBackend, TerminalMode};
pub use bindings::{Binding, BindingAction, InputKind, KeyboardBinding};
pub use font::{FontSettings, TerminalFont};
pub use paste::extract_html_data_image;
pub use pty::{PtyChild, PtyCommand, spawn_pty};
pub use theme::{query_color, set_query_theme, ColorPalette, TerminalTheme};
pub use view::{TerminalView, format_paste_bytes};
