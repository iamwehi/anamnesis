use crate::{Error, Request, Result, http};
use futures_util::{SinkExt, StreamExt};
use hl_schema::{Id, Read, cbor};
use std::{sync::Arc, time::Duration};
use tokio_tungstenite::{
    Connector, connect_async_tls_with_config,
    tungstenite::{Message, client::IntoClientRequest, http::HeaderValue, protocol::WebSocketConfig},
};

/// "Vault V has cursor N." It only says when to sync; nothing is believed because of it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Hint {
    pub vault: Id,
    pub cursor: u64,
}

type Socket = tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

/// An open connection to `GET /v1/stream`.
pub struct Stream {
    runtime: tokio::runtime::Runtime,
    socket: Socket,
}

impl Stream {
    pub const PATH: &str = "/v1/stream";

    /// `request` is a signed `GET` of [`Stream::PATH`].
    pub fn open(base: &str, request: &Request) -> Result<Self> {
        let base = http::check_url(base)?.replacen("http", "ws", 1);
        let mut call = format!("{base}{}", request.path).into_client_request().map_err(|_| Error::Malformed)?;
        for (name, value) in http::headers(request) {
            call.headers_mut().insert(name, HeaderValue::from_str(&value).map_err(|_| Error::Malformed)?);
        }
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().map_err(|_| Error::Offline)?;
        let config = WebSocketConfig::default().max_message_size(Some(1024));
        let tls = Connector::Rustls(Arc::new(http::tls()?));
        let connecting = connect_async_tls_with_config(call, Some(config), false, Some(tls));
        let socket = runtime.block_on(async { tokio::time::timeout(Duration::from_secs(15), connecting).await });
        let (socket, _) = socket.map_err(|_| Error::Offline)?.map_err(|_| Error::Offline)?;
        Ok(Self { runtime, socket })
    }

    /// Waits for a hint; `None` if the time is over. An error means that the connection is gone: open a new one, and
    /// sync first, because hints in between are lost.
    pub fn next(&mut self, wait: Duration) -> Result<Option<Hint>> {
        let socket = &mut self.socket;
        self.runtime.block_on(async {
            tokio::time::timeout(wait, async {
                loop {
                    match socket.next().await {
                        Some(Ok(Message::Binary(b))) => {
                            let v = cbor::decode(&b)?;
                            let (vault, cursor) = (v.need("vault")?.as_fixed()?, v.need("cursor")?.as_u64()?);
                            return Ok(Hint { vault, cursor });
                        }
                        // The answer to a ping is queued by the library and must be sent.
                        Some(Ok(Message::Ping(_))) => socket.flush().await.map_err(|_| Error::Offline)?,
                        Some(Ok(Message::Close(_)) | Err(_)) | None => return Err(Error::Offline),
                        Some(Ok(_)) => {}
                    }
                }
            })
            .await
            .map_or(Ok(None), |hint| hint.map(Some))
        })
    }
}
