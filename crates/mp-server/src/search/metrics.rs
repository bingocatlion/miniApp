//! Search query counters consumed by the fallback alert.

use parking_lot::Mutex;
use std::{collections::BTreeMap, fmt::Write, sync::LazyLock};

type QueryLabels = (&'static str, &'static str, bool);
static SEARCH_QUERIES: LazyLock<Mutex<BTreeMap<QueryLabels, u64>>> =
    LazyLock::new(Default::default);

/// Counts a completed query using the configured engine and the actual fallback decision.
pub(super) fn record_query(surface: &'static str, engine: &'static str, fallback: bool) {
    *SEARCH_QUERIES
        .lock()
        .entry((surface, engine, fallback))
        .or_default() += 1;
}

/// Exposes search counters without tenant identifiers or query parameters.
pub(crate) fn append_prometheus_metrics(output: &mut String) {
    output.push_str("# HELP mp_search_queries_total Completed search queries by execution path\n");
    output.push_str("# TYPE mp_search_queries_total counter\n");
    for ((surface, engine, fallback), count) in SEARCH_QUERIES.lock().iter() {
        let _ = writeln!(
            output,
            "mp_search_queries_total{{surface=\"{surface}\",engine=\"{engine}\",fallback=\"{fallback}\"}} {count}"
        );
    }
}
