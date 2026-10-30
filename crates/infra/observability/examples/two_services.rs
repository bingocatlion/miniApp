//! Two "services" in one process talking over real TCP with W3C `traceparent` (AB-P0-11 example).
//!
//! cargo run -p mp-observability --example two_services
//! cargo run -p mp-observability --features otlp --example two_services   # with OTEL_EXPORTER_OTLP_ENDPOINT=http://127.0.0.1:4317
//! Prints one scrubbed JSON line per event; both services' lines share one trace_id.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};

use mp_observability::layer::ServiceInfo;
use mp_observability::{init, propagation};

fn info() -> ServiceInfo {
    ServiceInfo {
        service: "ab-example".into(),
        domain: "Core".into(),
        env: "dev".into(),
        region: "local".into(),
        version: env!("CARGO_PKG_VERSION").into(),
        hash_key: b"dev-only-hash-key".to_vec(),
    }
}

/// Service B: reads the request headers, continues the caller's trace, answers 200.
fn serve_one(listener: &TcpListener) {
    let Ok((stream, _)) = listener.accept() else {
        return;
    };
    let mut reader = BufReader::new(stream.try_clone().expect("clone"));
    let mut headers = HashMap::new();
    let mut line = String::new();
    while reader.read_line(&mut line).is_ok_and(|n| n > 0) && line.trim_end() != "" {
        if let Some((k, v)) = line.trim_end().split_once(": ") {
            headers.insert(k.to_ascii_lowercase(), v.to_string());
        }
        line.clear();
    }
    let span = tracing::info_span!(
        "svc_b.handle",
        op = "example.Handle",
        account_ref = "acc_demo_person"
    );
    propagation::set_remote_parent(&span, &headers);
    let _g = span.enter();
    tracing::info!(
        outcome = "ok",
        content_envelope = "hello from a user",
        "handled"
    );
    let mut s = stream;
    let _ = s.write_all(b"HTTP/1.1 200 OK\r\ncontent-length: 0\r\n\r\n");
}

fn main() {
    let _guard = init::init(info(), "info");
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let addr = listener.local_addr().expect("addr");
    let server = std::thread::spawn(move || serve_one(&listener));
    {
        let span = tracing::info_span!(
            "svc_a.call",
            op = "example.Call",
            tenant_ref = "tenant_demo"
        );
        let _g = span.enter();
        let mut req = String::from("GET /handle HTTP/1.1\r\n");
        for (k, v) in propagation::inject_current() {
            req.push_str(&format!("{k}: {v}\r\n"));
        }
        req.push_str("\r\n");
        let mut s = TcpStream::connect(addr).expect("connect");
        s.write_all(req.as_bytes()).expect("send");
        let mut first = String::new();
        let _ = BufReader::new(s).read_line(&mut first);
        tracing::info!(
            outcome = "ok",
            status = first.trim_end(),
            "called service b"
        );
    }
    let _ = server.join();
}
