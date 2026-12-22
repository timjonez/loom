//! Loom Remote Control: lets a paired phone drive Loom over a private
//! network (Tailscale or LAN). A TLS WebSocket gateway serves the same
//! methods as the local control socket, plus live status events and
//! terminal screens. See `docs/remote-protocol.md`.

pub mod auth;
pub mod controller;
pub mod net;
pub mod protocol;
pub mod server;
pub mod settings;
pub mod tls;

pub use loom_core::qr;

pub use controller::{PairingInfo, RemoteControlMethods, RemoteController, RemoteStatus};
pub use settings::RemoteSettings;
