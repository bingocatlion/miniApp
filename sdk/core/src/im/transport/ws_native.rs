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
    Tcp(WsIoSocket),
}

impl WsIo {
    fn ws_stream(&mut self) -> &mut Underlying {
        match self {
            WsIo::Tcp(socket) => &mut socket.ws,
        }
    }

    fn read_buffer(&self) -> &Bytes {
        match self {
            WsIo::Tcp(socket) => &socket.read_buffer,
        }
    }

    fn read_buffer_mut(&mut self) -> &mut Bytes {
        match self {
            WsIo::Tcp(socket) => &mut socket.read_buffer,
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
            Poll::Ready(Some(Err(e))) => Poll::Ready(Err(io::Error::other(e))),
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

/// Reports bytes accepted by the WebSocket sink, leaving delivery to `poll_flush`.
fn poll_ws_write(socket: &mut WsIo, cx: &mut Context<'_>, buf: &[u8]) -> Poll<io::Result<usize>> {
    if buf.is_empty() {
        return Poll::Ready(Ok(0));
    }
    let mut stream = Pin::new(socket.ws_stream());
    std::task::ready!(stream.as_mut().poll_ready(cx)).map_err(io::Error::other)?;
    stream
        .start_send(Message::Binary(buf.to_vec()))
        .map_err(io::Error::other)?;
    Poll::Ready(Ok(buf.len()))
}

fn poll_ws_flush(socket: &mut WsIo, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
    Pin::new(socket.ws_stream())
        .poll_flush(cx)
        .map_err(io::Error::other)
}

fn poll_ws_close(socket: &mut WsIo, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
    Pin::new(socket.ws_stream())
        .poll_close(cx)
        .map_err(io::Error::other)
}

impl AsyncRead for WsIo {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        poll_ws_read(&mut self, cx, buf)
    }
}

impl AsyncWrite for WsIo {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        poll_ws_write(&mut self, cx, buf)
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        poll_ws_flush(&mut self, cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        poll_ws_close(&mut self, cx)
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
        Ok(Self(WsIo::Tcp(WsIoSocket::new(ws_stream))))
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
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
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

    /// A retried write on a backpressured socket must not enqueue a second copy of a Wire2 record.
    #[tokio::test]
    async fn should_deliver_each_websocket_write_once_when_flush_is_backpressured() {
        let listener = tokio::net::TcpSocket::new_v4().unwrap();
        listener.set_recv_buffer_size(16 * 1024).unwrap();
        listener.bind("127.0.0.1:0".parse().unwrap()).unwrap();
        let listener = listener.listen(1).unwrap();
        let client = tokio::net::TcpSocket::new_v4().unwrap();
        client.set_send_buffer_size(16 * 1024).unwrap();
        let (client, (server, _)) = tokio::try_join!(
            client.connect(listener.local_addr().unwrap()),
            listener.accept()
        )
        .unwrap();
        use tokio_tungstenite::tungstenite::protocol::Role;
        let client =
            WebSocketStream::from_raw_socket(MaybeTlsStream::Plain(client), Role::Client, None)
                .await;
        let mut sdk = NetStream(WsIo::Tcp(WsIoSocket::new(client)));
        let mut peer = WebSocketStream::from_raw_socket(server, Role::Server, None).await;

        let payload = vec![0x42; 1024 * 1024];
        let first_poll = {
            let mut cx = Context::from_waker(futures_util::task::noop_waker_ref());
            let first_poll = Pin::new(&mut sdk).poll_write(&mut cx, &payload);
            assert!(
                Pin::new(&mut sdk).poll_flush(&mut cx).is_pending(),
                "the unread peer must backpressure the flush"
            );
            first_poll
        };

        let writer = async {
            match first_poll {
                Poll::Ready(result) => assert_eq!(result.unwrap(), payload.len()),
                Poll::Pending => sdk.write_all(&payload).await.unwrap(),
            }
            sdk.flush().await.unwrap();
            sdk.write_all(b"next record").await.unwrap();
            sdk.flush().await.unwrap();
        };
        let reader = async {
            let first = peer.next().await.unwrap().unwrap();
            assert!(matches!(first, Message::Binary(data) if data == payload));
            let next = peer.next().await.unwrap().unwrap();
            assert!(
                matches!(next, Message::Binary(data) if data.as_slice() == b"next record"),
                "the second frame must be the next record"
            );
        };
        timeout(Duration::from_secs(10), async {
            tokio::join!(writer, reader)
        })
        .await
        .unwrap();
    }
}
