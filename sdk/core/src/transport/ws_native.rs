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

    match Pin::new(socket.ws_stream()).poll_next(cx) {
        Poll::Ready(Some(Ok(Message::Binary(data)))) => process_ws_data(socket, &data, buf),
        // wire2-spec §2: only binary wire2 frames; text is a protocol violation (WIRE_UNEXPECTED_FRAME)
        Poll::Ready(Some(Ok(Message::Text(_)))) => Poll::Ready(Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "WIRE_UNEXPECTED_FRAME: text frame on a wire2 channel",
        ))),
        Poll::Ready(Some(Ok(Message::Close(_)))) => Poll::Ready(Ok(())),
        Poll::Ready(Some(Ok(_))) => Poll::Ready(Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Only binary wire2 frames are supported",
        ))),
        Poll::Ready(Some(Err(e))) => Poll::Ready(Err(io::Error::new(io::ErrorKind::Other, e))),
        Poll::Ready(None) => Poll::Ready(Ok(())),
        Poll::Pending => Poll::Pending,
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
