//! Async multi-server client SDK for `loomd`.

pub mod config;
pub mod connection;
pub mod pool;
pub mod tls;

pub use config::{ParsedPairingUri, RemoteServerEntry, ServersConfig, parse_pairing_uri};
pub use connection::{
    ServerConnection, ServerEndpoint, ServerEvent, pair_remote, probe_fingerprint,
};
pub use pool::{ConnectionState, MultiServerPool, Scoped, ServerStatus};
