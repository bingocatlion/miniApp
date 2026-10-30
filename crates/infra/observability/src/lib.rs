//! Agent Base observability base (AB-P0-11; ADR-0014; docs/agent-base/detailed-design/ops/observability.md).
//!
//! - [`class`]: log class of every catalog field (A raw, B hmac hash, C digest, D redacted), embedded from
//!   `contracts/log-fields.json`; unknown fields are C (fail-safe).
//! - [`scrub`]: applies a class to a value and runs the pattern layer (phone, email, ID card, bank card, JWT, bearer,
//!   provider keys) over every raw string; hits are counted ([`scrub::pattern_hits`]).
//! - [`types`]: `Secret<T>` (D), `Sensitive<T>` (C) and `PersonRef` (B) wrappers whose `Debug`/`Display` never print the value.
//! - [`layer`]: a `tracing` Layer that writes one JSON line per event in the observability.md §2 schema, with the
//!   OTel trace/span ids of the current span; every field goes through the scrubber.
//! - [`propagation`]: W3C `traceparent` inject/extract for carrying a trace across services.
//! - [`init`]: installs OTel tracing + JSON logs (+ OTLP export with the `otlp` feature).

#![forbid(unsafe_code)]

pub mod class;
pub mod init;
pub mod layer;
pub mod propagation;
pub mod scrub;
pub mod types;
