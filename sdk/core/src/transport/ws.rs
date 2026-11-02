#[cfg(target_arch = "wasm32")]
use futures_util::TryFutureExt;

#[cfg(target_arch = "wasm32")]
use std::io;
#[cfg(target_arch = "wasm32")]
use ws_stream_wasm::{WsErr, WsMessage, WsStream};

#[cfg(target_arch = "wasm32")]
type WsIo = async_io_stream::IoStream<SafeWsStreamIo, Vec<u8>>;
#[cfg(target_arch = "wasm32")]
#[allow(dead_code)]
pub type ReadHalf<'a> = futures_util::io::ReadHalf<&'a mut WsIo>;
#[cfg(target_arch = "wasm32")]
#[allow(dead_code)]
pub type WriteHalf<'a> = futures_util::io::WriteHalf<&'a mut WsIo>;

#[cfg(target_arch = "wasm32")]
pub struct NetStream(WsIo);

#[cfg(target_arch = "wasm32")]
#[derive(Debug)]
pub(in crate::transport) struct SafeWsStreamIo {
    inner: WsStream,
}

#[cfg(target_arch = "wasm32")]
impl SafeWsStreamIo {
    fn new(inner: WsStream) -> Self {
        Self { inner }
    }
}

#[cfg(target_arch = "wasm32")]
impl futures_util::Stream for SafeWsStreamIo {
    type Item = Result<Vec<u8>, io::Error>;

    fn poll_next(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Option<Self::Item>> {
        // wire2-spec §2: only binary wire2 frames; text is a protocol violation (WIRE_UNEXPECTED_FRAME)
        std::pin::Pin::new(&mut self.inner)
            .poll_next(cx)
            .map(|opt| {
                opt.map(|msg| match msg {
                    WsMessage::Binary(bytes) => Ok(bytes),
                    WsMessage::Text(_) => Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "WIRE_UNEXPECTED_FRAME: text frame on a wire2 channel",
                    )),
                })
            })
    }
}

#[cfg(target_arch = "wasm32")]
impl futures_util::Sink<Vec<u8>> for SafeWsStreamIo {
    type Error = io::Error;

    fn poll_ready(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Result<(), Self::Error>> {
        std::pin::Pin::new(&mut self.inner)
            .poll_ready(cx)
            .map(|res| res.map_err(map_ws_err))
    }

    fn start_send(mut self: std::pin::Pin<&mut Self>, item: Vec<u8>) -> Result<(), Self::Error> {
        std::pin::Pin::new(&mut self.inner)
            .start_send(item.into())
            .map_err(map_ws_err)
    }

    fn poll_flush(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Result<(), Self::Error>> {
        std::pin::Pin::new(&mut self.inner)
            .poll_flush(cx)
            .map(|res| res.map_err(map_ws_err))
    }

    fn poll_close(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Result<(), Self::Error>> {
        std::pin::Pin::new(&mut self.inner)
            .poll_close(cx)
            .map(|res| res.map_err(map_ws_err))
    }
}

#[cfg(target_arch = "wasm32")]
fn map_ws_err(err: WsErr) -> io::Error {
    let kind = match err {
        WsErr::ConnectionNotOpen => io::ErrorKind::NotConnected,
        WsErr::InvalidUrl { .. } => io::ErrorKind::InvalidInput,
        WsErr::InvalidCloseCode { .. } => io::ErrorKind::InvalidInput,
        WsErr::ReasonStringToLong => io::ErrorKind::InvalidInput,
        WsErr::ConnectionFailed { .. } => io::ErrorKind::ConnectionRefused,
        WsErr::InvalidEncoding => io::ErrorKind::InvalidData,
        WsErr::CantDecodeBlob => io::ErrorKind::InvalidData,
        WsErr::UnknownDataType => io::ErrorKind::InvalidData,
        WsErr::InvalidWsState { .. } => io::ErrorKind::InvalidData,
        WsErr::Unknown(_) => io::ErrorKind::Other,
        _ => io::ErrorKind::Other,
    };
    io::Error::new(kind, err.to_string())
}

#[cfg(all(test, target_arch = "wasm32"))]
mod tests {
    use super::*;
    use wasm_bindgen_test::wasm_bindgen_test;

    wasm_bindgen_test::wasm_bindgen_test_configure!(run_in_browser);

    #[wasm_bindgen_test]
    fn map_ws_err_handles_known_variants() {
        let err = WsErr::InvalidUrl {
            supplied: "ws://invalid".to_string(),
        };
        let mapped = map_ws_err(err);
        assert_eq!(mapped.kind(), io::ErrorKind::InvalidInput);
    }
}

#[cfg(target_arch = "wasm32")]
impl NetStream {
    #[allow(dead_code)]
    pub(in crate::transport) fn split(&mut self) -> (ReadHalf<'_>, WriteHalf<'_>) {
        futures_util::AsyncReadExt::split(&mut self.0)
    }

    /// Connect the WebSocket bearer; credentials travel in the wire2 msg3, never in text frames.
    pub async fn connect(address: &str) -> Result<Self, crate::errors::SdkError> {
        // Connect without requiring specific subprotocols
        let (_, wsio) = ws_stream_wasm::WsMeta::connect(address, None)
            .map_err(|err| {
                crate::errors::SdkError::network(format!("failed to connect to websocket: {}", err))
            })
            .await?;
        Ok(Self(async_io_stream::IoStream::new(SafeWsStreamIo::new(
            wsio,
        ))))
    }
}

#[cfg(target_arch = "wasm32")]
impl tokio::io::AsyncRead for NetStream {
    fn poll_read(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &mut tokio::io::ReadBuf<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        let unfilled = buf.initialize_unfilled();
        match futures_util::AsyncRead::poll_read(std::pin::Pin::new(&mut self.0), cx, unfilled) {
            std::task::Poll::Ready(Ok(read)) => {
                buf.advance(read);
                std::task::Poll::Ready(Ok(()))
            }
            std::task::Poll::Ready(Err(err)) => std::task::Poll::Ready(Err(err)),
            std::task::Poll::Pending => std::task::Poll::Pending,
        }
    }
}

#[cfg(target_arch = "wasm32")]
impl tokio::io::AsyncWrite for NetStream {
    fn poll_write(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &[u8],
    ) -> std::task::Poll<std::io::Result<usize>> {
        futures_util::AsyncWrite::poll_write(std::pin::Pin::new(&mut self.0), cx, buf)
    }

    fn poll_flush(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        futures_util::AsyncWrite::poll_flush(std::pin::Pin::new(&mut self.0), cx)
    }

    fn poll_shutdown(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        futures_util::AsyncWrite::poll_close(std::pin::Pin::new(&mut self.0), cx)
    }
}
