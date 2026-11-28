//! Wire2 transport selection, endpoint settings and platform sockets.

pub mod manager;
pub mod wire2;

#[cfg(not(target_arch = "wasm32"))]
mod tcp;
#[cfg(not(target_arch = "wasm32"))]
pub use tcp::NetStream as TcpNetStream;

#[cfg(not(target_arch = "wasm32"))]
mod ws_native;
#[cfg(not(target_arch = "wasm32"))]
pub use ws_native::NetStream as WsNativeNetStream;

#[cfg(target_arch = "wasm32")]
mod ws;
#[cfg(target_arch = "wasm32")]
pub use ws::NetStream as WasmWsNetStream;
