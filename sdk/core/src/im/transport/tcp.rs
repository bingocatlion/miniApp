use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
pub use tokio::net::tcp::{ReadHalf, WriteHalf};
use tokio::net::TcpStream;
use tracing::info;

use crate::errors::SdkError;
use std::pin::Pin;
use std::task::{Context, Poll};

pub enum NetStream {
    Tcp(TcpStream),
}

impl NetStream {
    pub fn split(&mut self) -> (ReadHalf<'_>, WriteHalf<'_>) {
        match self {
            NetStream::Tcp(stream) => stream.split(),
        }
    }

    pub async fn connect(addr: &str) -> Result<Self, SdkError> {
        info!("connecting tcp to {}", addr);
        let stream = TcpStream::connect(addr)
            .await
            .map_err(|e| SdkError::network(format!("tcp connect failed: {}", e)))?;
        Ok(NetStream::Tcp(stream))
    }
}

impl AsyncRead for NetStream {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        match &mut *self {
            NetStream::Tcp(stream) => Pin::new(stream).poll_read(cx, buf),
        }
    }
}

impl AsyncWrite for NetStream {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        match &mut *self {
            NetStream::Tcp(stream) => Pin::new(stream).poll_write(cx, buf),
        }
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        match &mut *self {
            NetStream::Tcp(stream) => Pin::new(stream).poll_flush(cx),
        }
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        match &mut *self {
            NetStream::Tcp(stream) => Pin::new(stream).poll_shutdown(cx),
        }
    }
}
