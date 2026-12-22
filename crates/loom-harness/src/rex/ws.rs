//! WebSockets over a Rex server's Unix socket.

use anyhow::{Context, Result, anyhow};
use std::path::Path;
use std::time::Duration;
use tokio::net::UnixStream;
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::HeaderValue;

pub type Conn = WebSocketStream<UnixStream>;

pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

pub async fn connect(sock: &Path, path: &str, subprotocol: &str) -> Result<Conn> {
    let stream = tokio::time::timeout(CONNECT_TIMEOUT, UnixStream::connect(sock))
        .await
        .map_err(|_| anyhow!("timed out connecting to the Rex server at {}", sock.display()))?
        .with_context(|| format!("connect to the Rex server at {}", sock.display()))?;
    // The host name is never resolved; the request goes over the socket.
    let mut req = format!("ws://rex{path}").into_client_request()?;
    req.headers_mut()
        .insert("Sec-WebSocket-Protocol", HeaderValue::from_str(subprotocol)?);
    let (conn, _resp) = tokio::time::timeout(
        CONNECT_TIMEOUT,
        tokio_tungstenite::client_async(req, stream),
    )
    .await
    .map_err(|_| anyhow!("timed out opening {path} ({subprotocol})"))?
    .with_context(|| format!("open {path} ({subprotocol})"))?;
    Ok(conn)
}
