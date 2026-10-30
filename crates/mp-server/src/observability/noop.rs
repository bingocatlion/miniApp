//! No-op observability implementation for disabled exporters.

#[derive(Debug, Default, Clone, Copy)]
pub struct NoopSpan;

impl NoopSpan {
    pub fn record_error(&self, _error_type: &str) {}

    pub fn end(self) {}
}

pub fn noop_span(_name: &str) -> NoopSpan {
    NoopSpan
}
