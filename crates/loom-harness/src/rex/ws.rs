//! WebSockets over a Rex server's Unix socket.

use anyhow::{Context, Result};
use std::path::Path;
use tokio::net::UnixStream;
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::HeaderValue;

pub type Conn = WebSocketStream<UnixStream>;

pub async fn connect(sock: &Path, path: &str, subprotocol: &str) -> Result<Conn> {
    let stream = UnixStream::connect(sock)
        .await
        .with_context(|| format!("connect to the Rex server at {}", sock.display()))?;
    // The host name is never resolved; the request goes over the socket.
    let mut req = format!("ws://rex{path}").into_client_request()?;
    req.headers_mut()
        .insert("Sec-WebSocket-Protocol", HeaderValue::from_str(subprotocol)?);
    let (conn, _resp) = tokio_tungstenite::client_async(req, stream)
        .await
        .with_context(|| format!("open {path} ({subprotocol})"))?;
    Ok(conn)
}
