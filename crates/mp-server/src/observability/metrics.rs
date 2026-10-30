//! Metric formatting helpers shared by Prometheus text output and tests.

pub struct HistogramBuckets;

impl HistogramBuckets {
    pub fn rpc_latency_seconds() -> &'static [f64] {
        &[0.005, 0.01, 0.025, 0.05, 0.1, 0.25, 0.5, 1.0, 2.5, 5.0]
    }

    pub fn file_operation_seconds() -> &'static [f64] {
        &[0.01, 0.05, 0.1, 0.25, 0.5, 1.0, 2.5, 5.0, 10.0, 30.0]
    }
}

pub fn escape_label_value(value: &str) -> String {
    value
        .chars()
        .flat_map(|ch| match ch {
            '\\' => "\\\\".chars().collect::<Vec<_>>(),
            '"' => "\\\"".chars().collect::<Vec<_>>(),
            '\n' => "\\n".chars().collect::<Vec<_>>(),
            _ => vec![ch],
        })
        .collect()
}
