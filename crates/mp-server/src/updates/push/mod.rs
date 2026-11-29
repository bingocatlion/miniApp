//! 外部推送模块（FCM/APNS）。
//!
//! 当 WebSocket 投递失败（用户离线）时，通过外部推送服务发送通知。
//!
//! ## 架构
//!
//! - [`ExternalPushProvider`] — 外部推送服务抽象 trait
//! - [`FcmProvider`] — Firebase Cloud Messaging 提供者
//! - [`ApnsProvider`] — Apple Push Notification Service 提供者
//! - [`DeviceTokenStore`] — 设备推送 token 存储 trait
//! - [`ExternalPushService`] — 编排推送投递的服务层

pub mod apns;
#[cfg(feature = "diesel-backend")]
pub mod credential_source;
pub use mp_im::push::external_push_failure_store;
pub mod external_push_policy;
pub mod external_push_retry_worker;
pub mod external_push_runtime;
pub mod external_push_token_resolver;
pub mod fcm;
pub mod harmony;
pub(crate) mod plain_dm;
pub mod provider;
pub mod token_store;

pub use apns::ApnsProvider;
pub use external_push_failure_store::{
    ExternalPushEndpointIdentity, ExternalPushFailureRecord, ExternalPushFailureStatus,
    ExternalPushFailureStore, InMemoryExternalPushFailureStore,
};
pub use external_push_policy::PushDeliveryClass;
pub use external_push_retry_worker::{
    ExternalPushRetryMetricsSink, ExternalPushRetryRuntimeConfig, ExternalPushRetryWorker,
    ExternalPushRetryWorkerConfig, ExternalPushRetryWorkerReport,
};
pub use external_push_runtime::{
    build_external_push_providers_from_env, ExternalPushRuntimeHandle, ExternalPushRuntimeParts,
    ExternalPushRuntimeStartResult, ExternalPushRuntimeStartSkipped,
    ExternalPushRuntimeWorkerParts,
};
pub use external_push_token_resolver::{
    test_resolved_device_push_token, DeviceTokenEndpointPushResolver,
    EndpointExternalPushTokenResolver, ExternalPushTokenResolver,
    InMemoryExternalPushTokenResolver, ResolvedDevicePushToken, ResolvedDeviceTokenEndpoint,
    ResolvedExternalPushTarget,
};
pub use fcm::FcmProvider;
pub use provider::{ExternalPushProvider, PushPayload, PushResult, SharedExternalPushProvider};
pub use token_store::{DeviceToken, DeviceTokenStore, InMemoryDeviceTokenStore, PushPlatform};

#[cfg(test)]
pub(crate) mod test_http {
    /// PEM-armours a PKCS#8 DER key (`-----BEGIN PRIVATE KEY-----`, 64-column lines).
    pub(crate) fn pkcs8_pem(der: &[u8]) -> String {
        use base64::Engine as _;
        let b64 = base64::engine::general_purpose::STANDARD.encode(der);
        let mut pem = String::from("-----BEGIN PRIVATE KEY-----\n");
        for chunk in b64.as_bytes().chunks(64) {
            pem.push_str(std::str::from_utf8(chunk).expect("base64 is ASCII"));
            pem.push('\n');
        }
        pem.push_str("-----END PRIVATE KEY-----\n");
        pem
    }

    /// Creates a disposable RSA signing key for provider HTTP contracts.
    pub(crate) fn test_rsa_private_key() -> String {
        use aws_lc_rs::encoding::AsDer;
        use aws_lc_rs::rsa::{KeyPair, KeySize};
        let key = KeyPair::generate(KeySize::Rsa2048).expect("generate RSA key");
        let der: aws_lc_rs::encoding::Pkcs8V1Der = key.as_der().expect("encode PKCS#8");
        pkcs8_pem(der.as_ref())
    }

    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::mpsc;
    use std::thread;

    #[derive(Debug)]
    pub(crate) struct Request {
        pub method: String,
        pub path: String,
        pub headers: String,
        pub body: Vec<u8>,
    }

    /// Start a one-shot HTTP fixture with deterministic response ordering.
    pub(crate) fn spawn(
        responses: Vec<(u16, String)>,
    ) -> (String, mpsc::Receiver<Request>, thread::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind provider HTTP fixture");
        let address = listener.local_addr().expect("provider fixture address");
        let (requests_tx, requests_rx) = mpsc::channel();
        let handle = thread::spawn(move || {
            for (status, response_body) in responses {
                let (mut stream, _) = listener.accept().expect("accept provider request");
                let request = read_request(&mut stream);
                requests_tx.send(request).expect("send captured request");
                let reason = match status {
                    200 => "OK",
                    400 => "Bad Request",
                    401 => "Unauthorized",
                    404 => "Not Found",
                    429 => "Too Many Requests",
                    500 => "Internal Server Error",
                    _ => "Fixture Response",
                };
                let response = format!(
                    "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    response_body.len(),
                    response_body
                );
                stream
                    .write_all(response.as_bytes())
                    .expect("write provider fixture response");
            }
        });
        (format!("http://{address}"), requests_rx, handle)
    }

    fn read_request(stream: &mut std::net::TcpStream) -> Request {
        let mut bytes = Vec::new();
        let mut chunk = [0_u8; 4096];
        let header_end;
        loop {
            let read = stream.read(&mut chunk).expect("read provider request");
            assert!(read > 0, "provider request closed before headers");
            bytes.extend_from_slice(&chunk[..read]);
            if let Some(end) = bytes.windows(4).position(|window| window == b"\r\n\r\n") {
                header_end = end + 4;
                break;
            }
        }
        let header_text = String::from_utf8_lossy(&bytes[..header_end]).to_string();
        let content_length = header_text
            .lines()
            .find_map(|line| {
                let (name, value) = line.split_once(':')?;
                name.eq_ignore_ascii_case("content-length")
                    .then(|| value.trim().parse::<usize>().expect("content length"))
            })
            .unwrap_or(0);
        while bytes.len() < header_end + content_length {
            let read = stream.read(&mut chunk).expect("read provider request body");
            assert!(read > 0, "provider request closed before body");
            bytes.extend_from_slice(&chunk[..read]);
        }
        let request_line = header_text.lines().next().expect("request line");
        let mut parts = request_line.split_whitespace();
        let method = parts.next().unwrap_or_default().to_string();
        let path = parts.next().unwrap_or_default().to_string();
        Request {
            method,
            path,
            headers: header_text,
            body: bytes[header_end..header_end + content_length].to_vec(),
        }
    }
}
