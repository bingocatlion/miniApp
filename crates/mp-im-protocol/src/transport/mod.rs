//! Transport Module - 网络传输层
//!
//! 提供MessageContainer的网络传输协议实现。
//!
//! # 架构
//!
//! ```text
//! 应用层
//!   |
//!   v
//! MessageSender / MessageReceiver (connection.rs)
//!   |
//!   v
//! WireProtocol (wire.rs)
//!   |
//!   v
//! TCP/网络底层
//! ```
//!
//! # Wire format
//!
//! wire2 (ADR-0019, `crate::wire2`): 12-byte header `0xAB57 | version 2 | type | flags | reserved | header_len |
//! body_len`, Noise XK handshake frames and AEAD RECORD frames. The retired MCAV v1 framing is rejected.

pub mod connection;

// 导出主要的公共API
pub use connection::{
    BasicConnection, Connection, FrameReceiver, FrameSender, TransportConnection,
};
