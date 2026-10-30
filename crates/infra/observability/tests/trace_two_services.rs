//! L2 "trace 贯穿示例服务" (AB-P0-11): service A calls service B over real TCP with `traceparent`; the in-memory exporter
//! must show one trace (B's span is a child of A's) and both services' JSON logs must carry that trace id.
mod common;

use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};

use mp_observability::{init, propagation};
use opentelemetry::trace::TracerProvider as _;
use opentelemetry_sdk::trace::{InMemorySpanExporter, SdkTracerProvider};

#[test]
fn should_carry_one_trace_across_two_services_over_tcp() {
    let exporter = InMemorySpanExporter::default();
    let provider = SdkTracerProvider::builder()
        .with_simple_exporter(exporter.clone())
        .build();
    let (buf_a, buf_b) = (common::Buf::default(), common::Buf::default());
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let addr = listener.local_addr().expect("addr");

    let provider_b = provider.clone();
    let sink_b = buf_b.sink();
    let server = std::thread::spawn(move || {
        let sub = init::subscriber(
            common::info("svc-b"),
            sink_b,
            provider_b.tracer("svc-b"),
            "debug",
        );
        tracing::subscriber::with_default(sub, || {
            let (stream, _) = listener.accept().expect("accept");
            let mut reader = BufReader::new(stream.try_clone().expect("clone"));
            let mut headers = std::collections::HashMap::new();
            loop {
                let mut line = String::new();
                reader.read_line(&mut line).expect("read");
                let line = line.trim_end().to_string();
                if line.is_empty() {
                    break;
                }
                if let Some((k, v)) = line.split_once(": ") {
                    headers.insert(k.to_ascii_lowercase(), v.to_string());
                }
            }
            let span = tracing::info_span!("svc_b.handle", op = "svc_b.Handle");
            propagation::set_remote_parent(&span, &headers);
            let _g = span.enter();
            tracing::info!(outcome = "ok", "handled");
            let mut s = stream;
            s.write_all(b"HTTP/1.1 200 OK\r\ncontent-length: 0\r\n\r\n")
                .expect("reply");
        });
    });

    let sub = init::subscriber(
        common::info("svc-a"),
        buf_a.sink(),
        provider.tracer("svc-a"),
        "debug",
    );
    tracing::subscriber::with_default(sub, || {
        let span = tracing::info_span!("svc_a.call", op = "svc_a.Call");
        let _g = span.enter();
        let headers = propagation::inject_current();
        assert!(headers.contains_key("traceparent"), "traceparent injected");
        let mut s = TcpStream::connect(addr).expect("connect");
        let mut req = String::from("GET /handle HTTP/1.1\r\n");
        for (k, v) in &headers {
            req.push_str(&format!("{k}: {v}\r\n"));
        }
        req.push_str("\r\n");
        s.write_all(req.as_bytes()).expect("send");
        let mut first = String::new();
        BufReader::new(s).read_line(&mut first).expect("response");
        assert!(first.starts_with("HTTP/1.1 200"));
        tracing::info!(outcome = "ok", "called b");
    });
    server.join().expect("server thread");
    provider.force_flush().expect("flush");

    let spans = exporter.get_finished_spans().expect("spans");
    let a = spans
        .iter()
        .find(|s| s.name == "svc_a.call")
        .expect("span a");
    let b = spans
        .iter()
        .find(|s| s.name == "svc_b.handle")
        .expect("span b");
    assert_eq!(
        a.span_context.trace_id(),
        b.span_context.trace_id(),
        "one trace across both services"
    );
    assert_eq!(
        b.parent_span_id,
        a.span_context.span_id(),
        "B is a child of A"
    );
    let trace = a.span_context.trace_id().to_string();
    assert_eq!(buf_a.lines()[0]["trace_id"], trace.as_str());
    assert_eq!(buf_b.lines()[0]["trace_id"], trace.as_str());
    assert_eq!(
        buf_b.lines()[0]["span_id"],
        b.span_context.span_id().to_string().as_str()
    );
}
