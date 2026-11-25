//! Transport Connection - 网络连接管理
//!
//! The [`Connection`] trait carries exactly one wire2 frame per message (WebSocket binary message).
//! For byte streams (raw TCP+TLS profile) [`FrameSender`] / [`FrameReceiver`] move wire2 frames, cutting them
//! header-first so an unchecked length can never make the reader wait (wire2-spec §3).

use crate::error::{ProtocolError, ProtocolResult};
use crate::wire2::channel::FrameAccumulator;
use async_trait::async_trait;
use std::io::{Read, Write};

/// 网络连接特性 - 定义如何读写数据
pub trait TransportConnection: Send + Sync {
    /// 从网络读取数据
    fn read(&mut self, buf: &mut [u8]) -> ProtocolResult<usize>;

    /// 向网络写入数据
    fn write(&mut self, data: &[u8]) -> ProtocolResult<usize>;

    /// 刷新输出缓冲区
    fn flush(&mut self) -> ProtocolResult<()>;

    /// 关闭连接
    fn close(&mut self) -> ProtocolResult<()>;

    /// 获取远程地址（用于日志和调试）
    fn peer_addr(&self) -> Option<String>;
}

/// Asynchronous network connection trait for MessageClient and MessageServer
///
/// This trait provides a modern, async connection abstraction that supports multiple
/// transport protocols including TCP, WebSocket, and custom implementations. It includes
/// connection metadata for logging and debugging purposes.
///
/// # Thread Safety
///
/// Implementations must be `Send + Sync` to support concurrent access across threads.
/// The trait is designed to be used with `Arc<Mutex<T>>` or similar synchronization
/// primitives when shared between multiple tasks.
///
/// # Error Handling
///
/// All methods return [`ProtocolResult<T>`] which wraps potential network, serialization,
/// or protocol-level errors. Implementations should map transport-specific errors to
/// appropriate [`ProtocolError`] variants.
///
/// # Connection Lifecycle
///
/// 1. **Creation**: Connection is established (implementation-specific)
/// 2. **Active**: `is_connected()` returns `true`, `send()`/`receive()` work normally
/// 3. **Closed**: `close()` called or connection lost, `is_connected()` returns `false`
/// 4. **Error**: Operations fail with [`ProtocolError`], connection should be closed
///
/// # Example Implementation
///
/// ```rust,no_run
/// use mp_im_protocol::{transport::Connection, ProtocolResult, ProtocolError};
/// use async_trait::async_trait;
///
/// struct TcpConnection {
///     stream: tokio::net::TcpStream,
///     connection_id: String,
///     remote_addr: String,
/// }
///
/// #[async_trait]
/// impl Connection for TcpConnection {
///     async fn send(&mut self, data: &[u8]) -> ProtocolResult<()> {
///         use tokio::io::AsyncWriteExt;
///         self.stream.write_all(data).await
///             .map_err(|e| ProtocolError::InternalError(format!("Send failed: {}", e)))
///     }
///
///     async fn receive(&mut self) -> ProtocolResult<Vec<u8>> {
///         use tokio::io::AsyncReadExt;
///         let mut buffer = vec![0u8; 4096];
///         let n = self.stream.read(&mut buffer).await
///             .map_err(|e| ProtocolError::InternalError(format!("Receive failed: {}", e)))?;
///         buffer.truncate(n);
///         Ok(buffer)
///     }
///
///     async fn close(&mut self) -> ProtocolResult<()> {
///         // TCP streams close automatically on drop
///         Ok(())
///     }
///
///     fn is_connected(&self) -> bool {
///         // Implementation-specific connection check
///         true
///     }
///
///     fn connection_id(&self) -> String {
///         self.connection_id.clone()
///     }
///
///     fn remote_addr(&self) -> Option<String> {
///         Some(self.remote_addr.clone())
///     }
/// }
/// ```
///
/// # Platform Considerations
///
/// - **Native platforms**: Can implement TCP, Unix sockets, or other OS-level transports
/// - **WASM platforms**: Limited to WebSocket connections due to browser security restrictions
/// - **Testing**: Mock implementations should simulate network conditions and failures
#[async_trait]
pub trait Connection: Send + Sync {
    /// Whether ending this connection's receive loop also ends the online
    /// registry entry with the same connection id.
    ///
    /// Adapters that process one frame from a longer-lived transport must
    /// return `false`; the owner of that transport unregisters the connection
    /// when the actual socket closes.
    fn unregister_online_context_on_receive_end(&self) -> bool {
        true
    }

    /// Sends data over the connection
    ///
    /// This method should send all provided data or return an error. Partial sends
    /// are not supported - implementations must handle buffering internally.
    ///
    /// # Arguments
    /// * `data` - The bytes to send over the connection
    ///
    /// # Returns
    /// * `Ok(())` - All data was sent successfully
    /// * `Err(ProtocolError)` - Send failed due to network error, connection closed, or other issue
    ///
    /// # Errors
    ///
    /// Common error scenarios:
    /// - [`ProtocolError::InternalError`] - Network I/O error, connection closed
    /// - [`ProtocolError::InvalidMessageFormat`] - Data too large for transport
    ///
    /// # Example
    ///
    /// ```rust,no_run
    /// # use mp_im_protocol::{transport::Connection, ProtocolResult};
    /// # async fn example(mut conn: impl Connection) -> ProtocolResult<()> {
    /// let message = b"Hello, server!";
    /// conn.send(message).await?;
    /// println!("Message sent successfully");
    /// # Ok(())
    /// # }
    /// ```
    async fn send(&mut self, data: &[u8]) -> ProtocolResult<()>;

    /// Receives data from the connection
    ///
    /// This method blocks until data is available or the connection is closed.
    /// The returned data may be a partial message - higher-level protocols
    /// should handle message framing and reassembly.
    ///
    /// # Returns
    /// * `Ok(Vec<u8>)` - Data received from the connection (may be empty)
    /// * `Err(ProtocolError)` - Receive failed due to network error or connection closed
    ///
    /// # Errors
    ///
    /// Common error scenarios:
    /// - [`ProtocolError::InternalError`] - Network I/O error, connection closed by peer
    /// - [`ProtocolError::InvalidMessageFormat`] - Received malformed data
    ///
    /// # Example
    ///
    /// ```rust,no_run
    /// # use mp_im_protocol::{transport::Connection, ProtocolResult};
    /// # async fn example(mut conn: impl Connection) -> ProtocolResult<()> {
    /// loop {
    ///     match conn.receive().await {
    ///         Ok(data) if data.is_empty() => {
    ///             println!("Connection closed by peer");
    ///             break;
    ///         }
    ///         Ok(data) => {
    ///             println!("Received {} bytes", data.len());
    ///             // Process data...
    ///         }
    ///         Err(e) => {
    ///             eprintln!("Receive error: {}", e);
    ///             break;
    ///         }
    ///     }
    /// }
    /// # Ok(())
    /// # }
    /// ```
    async fn receive(&mut self) -> ProtocolResult<Vec<u8>>;

    /// Attempts to receive data without blocking the caller for long periods.
    ///
    /// Implementations that support non-blocking polling should override this
    /// method and return:
    /// - `Ok(Some(data))` when data is available
    /// - `Ok(None)` when no data is currently available
    ///
    /// The default implementation falls back to [`Connection::receive`] and is
    /// therefore blocking.
    async fn try_receive(&mut self) -> ProtocolResult<Option<Vec<u8>>> {
        self.receive().await.map(Some)
    }

    /// Closes the connection gracefully
    ///
    /// After calling this method, `is_connected()` should return `false` and
    /// subsequent `send()`/`receive()` calls should fail. The method should
    /// perform any necessary cleanup (flushing buffers, sending close frames, etc.).
    ///
    /// # Returns
    /// * `Ok(())` - Connection closed successfully
    /// * `Err(ProtocolError)` - Close operation failed (connection may still be unusable)
    ///
    /// # Example
    ///
    /// ```rust,no_run
    /// # use mp_im_protocol::{transport::Connection, ProtocolResult};
    /// # async fn example(mut conn: impl Connection) -> ProtocolResult<()> {
    /// // Gracefully close the connection
    /// conn.close().await?;
    /// assert!(!conn.is_connected());
    /// # Ok(())
    /// # }
    /// ```
    async fn close(&mut self) -> ProtocolResult<()>;

    /// Checks if the connection is still active
    ///
    /// This method provides a quick, non-blocking check of connection status.
    /// It should return `false` if the connection has been explicitly closed
    /// or if a previous operation detected a connection failure.
    ///
    /// # Returns
    /// * `true` - Connection appears to be active and usable
    /// * `false` - Connection is closed or in an error state
    ///
    /// # Note
    ///
    /// This method may not detect all connection failures immediately.
    /// Network issues might only be discovered when attempting to send/receive data.
    ///
    /// # Example
    ///
    /// ```rust,no_run
    /// # use mp_im_protocol::transport::Connection;
    /// # fn example(conn: &impl Connection) {
    /// if conn.is_connected() {
    ///     println!("Connection is active");
    /// } else {
    ///     println!("Connection is closed or failed");
    /// }
    /// # }
    /// ```
    fn is_connected(&self) -> bool;

    /// Gets the unique identifier for this connection
    ///
    /// The connection ID is used for logging, debugging, and tracking connection
    /// lifecycles. It should be unique within the application instance and
    /// remain constant for the lifetime of the connection.
    ///
    /// # Returns
    /// A string identifier that uniquely identifies this connection
    ///
    /// # Example Format
    ///
    /// Common formats include:
    /// - `"tcp-192.168.1.100:8080-1234567890"`
    /// - `"ws-client-session-abc123"`
    /// - `"conn-{uuid}"`
    ///
    /// # Example
    ///
    /// ```rust,no_run
    /// # use mp_im_protocol::transport::Connection;
    /// # fn example(conn: &impl Connection) {
    /// let id = conn.connection_id();
    /// println!("Processing connection: {}", id);
    /// # }
    /// ```
    fn connection_id(&self) -> String;

    /// Gets the remote address of the connection peer
    ///
    /// This method returns the network address of the remote peer, if available.
    /// The format depends on the transport protocol (e.g., "192.168.1.100:8080"
    /// for TCP, "wss://example.com/ws" for WebSocket).
    ///
    /// # Returns
    /// * `Some(String)` - Remote address in transport-specific format
    /// * `None` - Remote address not available or not applicable
    ///
    /// # Example
    ///
    /// ```rust,no_run
    /// # use mp_im_protocol::transport::Connection;
    /// # fn example(conn: &impl Connection) {
    /// match conn.remote_addr() {
    ///     Some(addr) => println!("Connected to: {}", addr),
    ///     None => println!("Remote address not available"),
    /// }
    /// # }
    /// ```
    fn remote_addr(&self) -> Option<String>;
}

/// 基础网络连接实现（用于测试和示例）
pub struct BasicConnection<T: Read + Write> {
    stream: T,
    peer_addr: Option<String>,
}

impl<T: Read + Write> BasicConnection<T> {
    pub fn new(stream: T, peer_addr: Option<String>) -> Self {
        Self { stream, peer_addr }
    }
}

impl<T: Read + Write + Send + Sync> TransportConnection for BasicConnection<T> {
    fn read(&mut self, buf: &mut [u8]) -> ProtocolResult<usize> {
        self.stream
            .read(buf)
            .map_err(|e| ProtocolError::InternalError(format!("Read failed: {}", e)))
    }

    fn write(&mut self, data: &[u8]) -> ProtocolResult<usize> {
        self.stream
            .write(data)
            .map_err(|e| ProtocolError::InternalError(format!("Write failed: {}", e)))
    }

    fn flush(&mut self) -> ProtocolResult<()> {
        self.stream
            .flush()
            .map_err(|e| ProtocolError::InternalError(format!("Flush failed: {}", e)))
    }

    fn close(&mut self) -> ProtocolResult<()> {
        // 标准TCP连接会在drop时自动关闭
        Ok(())
    }

    fn peer_addr(&self) -> Option<String> {
        self.peer_addr.clone()
    }
}

/// Stream sender: writes complete wire2 frames to a byte stream.
pub struct FrameSender {
    connection: Box<dyn TransportConnection>,
}

impl FrameSender {
    /// Wrap a stream.
    pub fn new(connection: Box<dyn TransportConnection>) -> Self {
        Self { connection }
    }

    /// Write one frame (already produced by a wire2 session) and flush.
    pub fn send_frame(&mut self, frame: &[u8]) -> ProtocolResult<()> {
        crate::wire2::frame::validate_header(frame, &Default::default())?;
        let mut written = 0;
        while written < frame.len() {
            let n = self.connection.write(&frame[written..])?;
            if n == 0 {
                return Err(ProtocolError::InternalError(
                    "stream closed while writing a frame".to_string(),
                ));
            }
            written += n;
        }
        self.connection.flush()
    }

    /// Peer address.
    pub fn peer_addr(&self) -> Option<String> {
        self.connection.peer_addr()
    }
}

/// Stream receiver: reads wire2 frames from a byte stream, validating each header before buffering the body.
pub struct FrameReceiver {
    connection: Box<dyn TransportConnection>,
    frames: FrameAccumulator,
    read_buf: Vec<u8>,
}

impl FrameReceiver {
    /// Wrap a stream.
    pub fn new(connection: Box<dyn TransportConnection>) -> Self {
        Self {
            connection,
            frames: FrameAccumulator::new(),
            read_buf: vec![0u8; 64 * 1024],
        }
    }

    /// Next complete frame; header violations (bad magic, MCAV, oversize) fail before more bytes are read.
    pub fn receive_frame(&mut self) -> ProtocolResult<Vec<u8>> {
        loop {
            if let Some(frame) = self.frames.next_frame()? {
                return Ok(frame);
            }
            let n = self.connection.read(&mut self.read_buf)?;
            if n == 0 {
                return Err(ProtocolError::InternalError("stream closed".to_string()));
            }
            self.frames.extend(&self.read_buf[..n]);
        }
    }

    /// Peer address.
    pub fn peer_addr(&self) -> Option<String> {
        self.connection.peer_addr()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lock::Mutex;
    use std::io::Cursor;
    use std::sync::Arc;

    // ============================================================================
    // Mock连接实现
    // ============================================================================

    struct MockConnection {
        data: Vec<u8>,
        position: usize,
        written: Vec<u8>,
        peer_addr: Option<String>,
        read_error: Option<String>,
        write_error: Option<String>,
        reads_remaining: usize, // 控制多少次读取后返回0
    }

    impl MockConnection {
        fn new(data: Vec<u8>, peer_addr: Option<String>) -> Self {
            Self {
                data,
                position: 0,
                written: Vec::new(),
                peer_addr,
                read_error: None,
                write_error: None,
                reads_remaining: usize::MAX,
            }
        }

        fn with_read_error(mut self, error: String) -> Self {
            self.read_error = Some(error);
            self
        }

        fn with_write_error(mut self, error: String) -> Self {
            self.write_error = Some(error);
            self
        }

        #[allow(dead_code)]
        fn written_data(&self) -> Vec<u8> {
            self.written.clone()
        }
    }

    impl Read for MockConnection {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            if let Some(ref error) = self.read_error {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::Other,
                    error.clone(),
                ));
            }
            if self.reads_remaining == 0 {
                return Ok(0); // EOF
            }
            self.reads_remaining = self.reads_remaining.saturating_sub(1);

            let n = std::cmp::min(buf.len(), self.data.len() - self.position);
            if n > 0 {
                buf[0..n].copy_from_slice(&self.data[self.position..self.position + n]);
                self.position += n;
            }
            Ok(n)
        }
    }

    impl Write for MockConnection {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            if let Some(ref error) = self.write_error {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::Other,
                    error.clone(),
                ));
            }
            self.written.extend_from_slice(buf);
            Ok(buf.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    impl TransportConnection for MockConnection {
        fn read(&mut self, buf: &mut [u8]) -> ProtocolResult<usize> {
            Read::read(self, buf)
                .map_err(|e| ProtocolError::InternalError(format!("Read failed: {}", e)))
        }

        fn write(&mut self, data: &[u8]) -> ProtocolResult<usize> {
            Write::write(self, data)
                .map_err(|e| ProtocolError::InternalError(format!("Write failed: {}", e)))
        }

        fn flush(&mut self) -> ProtocolResult<()> {
            Write::flush(self)
                .map_err(|e| ProtocolError::InternalError(format!("Flush failed: {}", e)))
        }

        fn close(&mut self) -> ProtocolResult<()> {
            Ok(())
        }

        fn peer_addr(&self) -> Option<String> {
            self.peer_addr.clone()
        }
    }

    // ============================================================================
    // Mock async Connection implementation for testing
    // ============================================================================

    struct MockAsyncConnection {
        inner: Arc<Mutex<MockAsyncConnectionInner>>,
    }

    struct MockAsyncConnectionInner {
        send_buffer: Vec<u8>,
        receive_buffer: Vec<u8>,
        is_connected: bool,
        connection_id: String,
        remote_addr: Option<String>,
        send_error: Option<String>,
        receive_error: Option<String>,
    }

    impl MockAsyncConnection {
        fn new(connection_id: String, remote_addr: Option<String>) -> Self {
            Self {
                inner: Arc::new(Mutex::new(MockAsyncConnectionInner {
                    send_buffer: Vec::new(),
                    receive_buffer: Vec::new(),
                    is_connected: true,
                    connection_id,
                    remote_addr,
                    send_error: None,
                    receive_error: None,
                })),
            }
        }

        fn with_receive_data(self, data: Vec<u8>) -> Self {
            self.inner.lock().receive_buffer = data;
            self
        }

        fn with_send_error(self, error: String) -> Self {
            self.inner.lock().send_error = Some(error);
            self
        }

        fn with_receive_error(self, error: String) -> Self {
            self.inner.lock().receive_error = Some(error);
            self
        }

        fn disconnect(&self) {
            self.inner.lock().is_connected = false;
        }

        fn get_sent_data(&self) -> Vec<u8> {
            self.inner.lock().send_buffer.clone()
        }
    }

    #[async_trait]
    impl Connection for MockAsyncConnection {
        async fn send(&mut self, data: &[u8]) -> ProtocolResult<()> {
            let mut inner = self.inner.lock();

            if let Some(ref error) = inner.send_error {
                return Err(ProtocolError::InternalError(error.clone()));
            }

            if !inner.is_connected {
                return Err(ProtocolError::InternalError(
                    "Connection closed".to_string(),
                ));
            }

            inner.send_buffer.extend_from_slice(data);
            Ok(())
        }

        async fn receive(&mut self) -> ProtocolResult<Vec<u8>> {
            let mut inner = self.inner.lock();

            if let Some(ref error) = inner.receive_error {
                return Err(ProtocolError::InternalError(error.clone()));
            }

            if !inner.is_connected {
                return Err(ProtocolError::InternalError(
                    "Connection closed".to_string(),
                ));
            }

            if inner.receive_buffer.is_empty() {
                return Err(ProtocolError::InternalError(
                    "No data available".to_string(),
                ));
            }

            Ok(std::mem::take(&mut inner.receive_buffer))
        }

        async fn close(&mut self) -> ProtocolResult<()> {
            self.inner.lock().is_connected = false;
            Ok(())
        }

        fn is_connected(&self) -> bool {
            self.inner.lock().is_connected
        }

        fn connection_id(&self) -> String {
            self.inner.lock().connection_id.clone()
        }

        fn remote_addr(&self) -> Option<String> {
            self.inner.lock().remote_addr.clone()
        }
    }

    // ============================================================================
    // TransportConnection 特性测试
    // ============================================================================

    #[test]
    fn test_basic_connection_creation() {
        let data = vec![1, 2, 3, 4, 5];
        let cursor = Cursor::new(data);
        let conn = BasicConnection::new(cursor, Some("localhost:8080".to_string()));

        assert_eq!(conn.peer_addr(), Some("localhost:8080".to_string()));
    }

    #[test]
    fn test_basic_connection_without_peer_addr() {
        let data = vec![1, 2, 3];
        let cursor = Cursor::new(data);
        let conn = BasicConnection::new(cursor, None);

        assert_eq!(conn.peer_addr(), None);
    }

    // ============================================================================
    // Connection trait tests (async)
    // ============================================================================

    #[tokio::test]
    async fn test_connection_send_receive() {
        let mut conn = MockAsyncConnection::new(
            "test-conn-1".to_string(),
            Some("127.0.0.1:8080".to_string()),
        );

        // Test send
        let data = vec![1, 2, 3, 4, 5];
        let result = conn.send(&data).await;
        assert!(result.is_ok());

        // Verify sent data
        let sent = conn.get_sent_data();
        assert_eq!(sent, data);
    }

    #[tokio::test]
    async fn test_connection_receive() {
        let receive_data = vec![10, 20, 30, 40];
        let mut conn = MockAsyncConnection::new(
            "test-conn-2".to_string(),
            Some("192.168.1.1:9000".to_string()),
        )
        .with_receive_data(receive_data.clone());

        // Test receive
        let result = conn.receive().await;
        assert!(result.is_ok());
        assert_eq!(result.unwrap(), receive_data);
    }

    #[tokio::test]
    async fn test_connection_close() {
        let mut conn = MockAsyncConnection::new("test-conn-3".to_string(), None);

        // Initially connected
        assert!(conn.is_connected());

        // Close connection
        let result = conn.close().await;
        assert!(result.is_ok());

        // Should be disconnected
        assert!(!conn.is_connected());
    }

    #[tokio::test]
    async fn test_connection_is_connected() {
        let conn =
            MockAsyncConnection::new("test-conn-4".to_string(), Some("10.0.0.1:3000".to_string()));

        // Initially connected
        assert!(conn.is_connected());

        // Disconnect
        conn.disconnect();

        // Should be disconnected
        assert!(!conn.is_connected());
    }

    #[tokio::test]
    async fn test_connection_metadata() {
        let conn = MockAsyncConnection::new(
            "conn-12345".to_string(),
            Some("example.com:443".to_string()),
        );

        // Test connection_id
        assert_eq!(conn.connection_id(), "conn-12345");

        // Test remote_addr
        assert_eq!(conn.remote_addr(), Some("example.com:443".to_string()));
    }

    #[tokio::test]
    async fn test_connection_metadata_without_remote_addr() {
        let conn = MockAsyncConnection::new("conn-67890".to_string(), None);

        // Test connection_id
        assert_eq!(conn.connection_id(), "conn-67890");

        // Test remote_addr is None
        assert_eq!(conn.remote_addr(), None);
    }

    #[tokio::test]
    async fn test_connection_send_error() {
        let mut conn = MockAsyncConnection::new("test-conn-5".to_string(), None)
            .with_send_error("Network error".to_string());

        let data = vec![1, 2, 3];
        let result = conn.send(&data).await;

        assert!(result.is_err());
        match result {
            Err(ProtocolError::InternalError(msg)) => {
                assert_eq!(msg, "Network error");
            }
            _ => panic!("Expected InternalError"),
        }
    }

    #[tokio::test]
    async fn test_connection_receive_error() {
        let mut conn = MockAsyncConnection::new("test-conn-6".to_string(), None)
            .with_receive_error("Read timeout".to_string());

        let result = conn.receive().await;

        assert!(result.is_err());
        match result {
            Err(ProtocolError::InternalError(msg)) => {
                assert_eq!(msg, "Read timeout");
            }
            _ => panic!("Expected InternalError"),
        }
    }

    #[tokio::test]
    async fn test_connection_send_after_close() {
        let mut conn = MockAsyncConnection::new("test-conn-7".to_string(), None);

        // Close connection
        conn.close().await.unwrap();

        // Try to send after close
        let data = vec![1, 2, 3];
        let result = conn.send(&data).await;

        assert!(result.is_err());
        match result {
            Err(ProtocolError::InternalError(msg)) => {
                assert!(msg.contains("Connection closed"));
            }
            _ => panic!("Expected InternalError with 'Connection closed'"),
        }
    }

    #[tokio::test]
    async fn test_connection_receive_after_close() {
        let mut conn = MockAsyncConnection::new("test-conn-8".to_string(), None);

        // Close connection
        conn.close().await.unwrap();

        // Try to receive after close
        let result = conn.receive().await;

        assert!(result.is_err());
        match result {
            Err(ProtocolError::InternalError(msg)) => {
                assert!(msg.contains("Connection closed"));
            }
            _ => panic!("Expected InternalError with 'Connection closed'"),
        }
    }

    #[tokio::test]
    async fn test_connection_multiple_sends() {
        let mut conn = MockAsyncConnection::new(
            "test-conn-9".to_string(),
            Some("localhost:5000".to_string()),
        );

        // Send multiple times
        conn.send(&[1, 2, 3]).await.unwrap();
        conn.send(&[4, 5, 6]).await.unwrap();
        conn.send(&[7, 8, 9]).await.unwrap();

        // Verify all data was sent
        let sent = conn.get_sent_data();
        assert_eq!(sent, vec![1, 2, 3, 4, 5, 6, 7, 8, 9]);
    }

    #[tokio::test]
    async fn test_connection_empty_send() {
        let mut conn = MockAsyncConnection::new("test-conn-10".to_string(), None);

        // Send empty data
        let result = conn.send(&[]).await;
        assert!(result.is_ok());

        // Verify nothing was sent
        let sent = conn.get_sent_data();
        assert_eq!(sent, Vec::<u8>::new());
    }

    // ============================================================================
    // FrameSender / FrameReceiver (wire2 stream profile)
    // ============================================================================

    fn record(byte: u8, len: usize) -> Vec<u8> {
        crate::wire2::frame::encode_frame(
            crate::wire2::frame::FrameType::Record,
            &[],
            &vec![byte; len],
        )
        .unwrap()
    }

    #[test]
    fn frame_sender_writes_whole_frames_and_refuses_non_wire2_bytes() {
        let conn = MockConnection::new(vec![], None);
        let mut sender = FrameSender::new(Box::new(conn));
        sender.send_frame(&record(1, 16)).unwrap();
        assert!(sender.send_frame(b"MCAV\0\x01\0\0\0\0\0\0").is_err());
    }

    #[test]
    fn frame_receiver_splits_back_to_back_frames() {
        let data = [record(1, 16), record(2, 40)].concat();
        let mut receiver = FrameReceiver::new(Box::new(MockConnection::new(data, None)));
        assert_eq!(receiver.receive_frame().unwrap(), record(1, 16));
        assert_eq!(receiver.receive_frame().unwrap(), record(2, 40));
        assert!(receiver.receive_frame().is_err(), "EOF");
    }

    #[test]
    fn frame_receiver_rejects_legacy_mcav_streams() {
        let mcav = hex::decode("4d4341560001000000000004000000040000000100000000").unwrap();
        let mut receiver = FrameReceiver::new(Box::new(MockConnection::new(mcav, None)));
        match receiver.receive_frame() {
            Err(ProtocolError::Wire(e)) => {
                assert_eq!(e.reason, crate::wire2::WireReason::WireLegacyMcav)
            }
            other => panic!("expected WIRE_LEGACY_MCAV, got {other:?}"),
        }
    }

    #[test]
    fn frame_receiver_rejects_oversized_length_without_waiting() {
        let mut hdr = vec![0xAB, 0x57, 2, 0x10, 0, 0, 0, 0];
        hdr.extend_from_slice(&u32::MAX.to_be_bytes());
        let mut receiver = FrameReceiver::new(Box::new(MockConnection::new(hdr, None)));
        match receiver.receive_frame() {
            Err(ProtocolError::Wire(e)) => {
                assert_eq!(e.reason, crate::wire2::WireReason::WireFrameTooLarge)
            }
            other => panic!("expected WIRE_FRAME_TOO_LARGE, got {other:?}"),
        }
    }

    #[test]
    fn frame_receiver_surfaces_network_errors() {
        let conn = MockConnection::new(vec![], Some("peer".into())).with_read_error("boom".into());
        let mut receiver = FrameReceiver::new(Box::new(conn));
        assert_eq!(receiver.peer_addr(), Some("peer".into()));
        assert!(receiver.receive_frame().is_err());
        let w = MockConnection::new(vec![], None).with_write_error("boom".into());
        assert!(FrameSender::new(Box::new(w))
            .send_frame(&record(1, 16))
            .is_err());
    }
}
