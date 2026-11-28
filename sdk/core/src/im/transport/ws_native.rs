use bytes::{Buf, Bytes};
use futures_util::{Sink, Stream};
use std::io;
use std::pin::Pin;
use std::task::{Context, Poll};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio_tungstenite::{
    connect_async, tungstenite::protocol::Message, MaybeTlsStream, WebSocketStream,
};

type Underlying = WebSocketStream<MaybeTlsStream<tokio::net::TcpStream>>;

pub struct WsIoSocket {
    ws: Underlying,
    read_buffer: Bytes,
}

impl WsIoSocket {
    pub fn new(ws: Underlying) -> Self {
        Self {
            ws,
            read_buffer: Bytes::new(),
        }
    }
}

pub enum WsIo {
    TCP(WsIoSocket),
}

impl WsIo {
    fn ws_stream(&mut self) -> &mut Underlying {
        match self {
            WsIo::TCP(socket) => &mut socket.ws,
        }
    }

    fn read_buffer(&self) -> &Bytes {
        match self {
            WsIo::TCP(socket) => &socket.read_buffer,
        }
    }

    fn read_buffer_mut(&mut self) -> &mut Bytes {
        match self {
            WsIo::TCP(socket) => &mut socket.read_buffer,
        }
    }
}

/// Exposes binary payloads while the underlying WebSocket replies to transport keepalive.
fn poll_ws_read(
    socket: &mut WsIo,
    cx: &mut Context<'_>,
    buf: &mut ReadBuf<'_>,
) -> Poll<io::Result<()>> {
    if !socket.read_buffer().is_empty() {
        let to_copy = std::cmp::min(socket.read_buffer().len(), buf.remaining());
        buf.put_slice(&socket.read_buffer()[..to_copy]);
        socket.read_buffer_mut().advance(to_copy);
        return Poll::Ready(Ok(()));
    }

    loop {
        return match Pin::new(socket.ws_stream()).poll_next(cx) {
            Poll::Ready(Some(Ok(Message::Binary(data)))) => process_ws_data(socket, &data, buf),
            // Polling again drives tungstenite's queued Pong and keeps control frames out of Wire2.
            Poll::Ready(Some(Ok(Message::Ping(_) | Message::Pong(_)))) => continue,
            // Wire2-spec §2 restricts application messages to binary frames.
            Poll::Ready(Some(Ok(Message::Text(_)))) => Poll::Ready(Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "WIRE_UNEXPECTED_FRAME: text frame on a wire2 channel",
            ))),
            Poll::Ready(Some(Ok(Message::Close(_)))) | Poll::Ready(None) => Poll::Ready(Ok(())),
            Poll::Ready(Some(Ok(_))) => Poll::Ready(Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Only binary wire2 frames are supported",
            ))),
            Poll::Ready(Some(Err(e))) => Poll::Ready(Err(io::Error::new(io::ErrorKind::Other, e))),
            Poll::Pending => Poll::Pending,
        };
    }
}

fn process_ws_data(socket: &mut WsIo, data: &[u8], buf: &mut ReadBuf<'_>) -> Poll<io::Result<()>> {
    if data.is_empty() {
        return Poll::Ready(Ok(()));
    }

    let to_copy = std::cmp::min(data.len(), buf.remaining());
    buf.put_slice(&data[..to_copy]);

    if to_copy < data.len() {
        *socket.read_buffer_mut() = Bytes::from(data[to_copy..].to_vec());
    }

    Poll::Ready(Ok(()))
}

fn poll_ws_write(socket: &mut WsIo, cx: &mut Context<'_>, buf: &[u8]) -> Poll<io::Result<usize>> {
    if buf.is_empty() {
        return Poll::Ready(Ok(0));
    }
    let msg = Message::Binary(buf.to_vec());
    match Pin::new(socket.ws_stream()).poll_ready(cx) {
        Poll::Ready(Ok(())) => match Pin::new(socket.ws_stream()).start_send(msg) {
            Ok(()) => match Pin::new(socket.ws_stream()).poll_flush(cx) {
                Poll::Ready(Ok(())) => Poll::Ready(Ok(buf.len())),
                Poll::Ready(Err(e)) => Poll::Ready(Err(io::Error::new(io::ErrorKind::Other, e))),
                Poll::Pending => Poll::Pending,
            },
            Err(e) => Poll::Ready(Err(io::Error::new(io::ErrorKind::Other, e))),
        },
        Poll::Ready(Err(e)) => Poll::Ready(Err(io::Error::new(io::ErrorKind::Other, e))),
        Poll::Pending => Poll::Pending,
    }
}

fn poll_ws_flush(socket: &mut WsIo, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
    Pin::new(socket.ws_stream())
        .poll_flush(cx)
        .map_err(|e| io::Error::new(io::ErrorKind::Other, e))
}

fn poll_ws_close(socket: &mut WsIo, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
    Pin::new(socket.ws_stream())
        .poll_close(cx)
        .map_err(|e| io::Error::new(io::ErrorKind::Other, e))
}

impl AsyncRead for WsIo {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        poll_ws_read(&mut *self, cx, buf)
    }
}

impl AsyncWrite for WsIo {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        poll_ws_write(&mut *self, cx, buf)
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        poll_ws_flush(&mut *self, cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        poll_ws_close(&mut *self, cx)
    }
}

pub type ReadHalf<'a> = tokio::io::ReadHalf<&'a mut WsIo>;
pub type WriteHalf<'a> = tokio::io::WriteHalf<&'a mut WsIo>;

pub struct NetStream(WsIo);

impl NetStream {
    pub fn split(&mut self) -> (ReadHalf<'_>, WriteHalf<'_>) {
        tokio::io::split(&mut self.0)
    }

    /// Connect the WebSocket bearer. Credentials never travel in text frames: the wire2 handshake (msg3) carries
    /// them (`ClientConfig.wire.access_token`).
    pub async fn connect(address: &str) -> Result<Self, crate::errors::SdkError> {
        let (ws_stream, _) = connect_async(address).await.map_err(|err| {
            crate::errors::SdkError::network(format!("failed to connect to websocket: {}", err))
        })?;
        Ok(Self(WsIo::TCP(WsIoSocket::new(ws_stream))))
    }
}

impl AsyncRead for NetStream {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        Pin::new(&mut self.0).poll_read(cx, buf)
    }
}

impl AsyncWrite for NetStream {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.0).poll_write(cx, buf)
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.0).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.0).poll_shutdown(cx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures_util::{SinkExt, StreamExt};
    use tokio::io::AsyncReadExt;
    use tokio::time::{timeout, Duration};

    /// A platform WSS address must use TLS before sending the WebSocket upgrade.
    #[tokio::test]
    #[cfg(feature = "im")]
    async fn should_start_tls_for_platform_websocket_address() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = format!("wss://{}", listener.local_addr().unwrap());
        let peer = async {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut header = [0_u8; 5];
            socket.read_exact(&mut header).await.unwrap();
            assert_eq!(header[0], 22, "expected a TLS handshake record");
            assert_eq!(header[1], 3, "expected a TLS record version");
        };
        let ((), rejected) = timeout(Duration::from_secs(5), async {
            tokio::join!(peer, NetStream::connect(&address))
        })
        .await
        .unwrap();
        assert!(rejected.is_err(), "fixture has no trusted TLS identity");
    }

    /// Reads application data after replying to WebSocket keepalive without forwarding it to Wire2.
    #[tokio::test]
    async fn should_answer_websocket_ping_and_keep_reading_binary_data() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = format!("ws://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move {
            let (tcp, _) = listener.accept().await.unwrap();
            let mut ws = tokio_tungstenite::accept_async(tcp).await.unwrap();
            ws.send(Message::Ping(vec![1, 2, 3])).await.unwrap();
            let pong = timeout(Duration::from_secs(3), ws.next()).await.unwrap();
            assert!(matches!(pong, Some(Ok(Message::Pong(body))) if body == [1, 2, 3]));
            ws.send(Message::Pong(vec![])).await.unwrap();
            ws.send(Message::Binary(vec![6, 7, 8])).await.unwrap();
        });
        let mut sdk = NetStream::connect(&address).await.unwrap();
        let mut message = [0; 3];
        timeout(Duration::from_secs(3), sdk.read_exact(&mut message))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(message, [6, 7, 8]);
        server.await.unwrap();
    }
}
