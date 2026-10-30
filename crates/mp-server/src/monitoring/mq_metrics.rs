use std::collections::BTreeMap;
use std::fmt::Write;
use std::sync::RwLock;

use crate::observability::metrics::escape_label_value;

#[derive(Default)]
pub struct MqObservabilityMetrics {
    sent: RwLock<BTreeMap<SentKey, MessageStats>>,
    received: RwLock<BTreeMap<ReceivedKey, MessageStats>>,
    durations: RwLock<BTreeMap<DurationKey, u64>>,
    backlog: RwLock<BTreeMap<QueueKey, u64>>,
    consumer_lag: RwLock<BTreeMap<QueueKey, u64>>,
    dead_letter: RwLock<BTreeMap<QueueKey, u64>>,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct SentKey {
    topic: String,
    backend: String,
    status: String,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct ReceivedKey {
    topic: String,
    consumer_group: String,
    backend: String,
    status: String,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct DurationKey {
    operation: String,
    topic: String,
    consumer_group: String,
    backend: String,
    status: String,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct QueueKey {
    topic: String,
    consumer_group: String,
    backend: String,
}

#[derive(Debug, Default, Clone)]
struct MessageStats {
    count: u64,
    bytes: u64,
}

impl MqObservabilityMetrics {
    pub fn record_message_sent(
        &self,
        topic: &str,
        backend: &str,
        status: &str,
        duration_us: u64,
        bytes: u64,
    ) {
        let topic = normalize_topic(topic);
        let backend = normalize_backend(backend);
        let status = normalize_status(status);
        let key = SentKey {
            topic: topic.clone(),
            backend: backend.clone(),
            status: status.clone(),
        };

        let mut sent = self.sent.write().expect("mq metrics lock poisoned");
        let stats = sent.entry(key).or_default();
        stats.count = stats.count.saturating_add(1);
        stats.bytes = stats.bytes.saturating_add(bytes);
        drop(sent);

        self.record_duration("send", &topic, "none", &backend, &status, duration_us);
    }

    pub fn record_message_received(
        &self,
        topic: &str,
        consumer_group: &str,
        backend: &str,
        status: &str,
        duration_us: u64,
        bytes: u64,
    ) {
        let topic = normalize_topic(topic);
        let consumer_group = normalize_consumer_group(consumer_group);
        let backend = normalize_backend(backend);
        let status = normalize_status(status);
        let key = ReceivedKey {
            topic: topic.clone(),
            consumer_group: consumer_group.clone(),
            backend: backend.clone(),
            status: status.clone(),
        };

        let mut received = self.received.write().expect("mq metrics lock poisoned");
        let stats = received.entry(key).or_default();
        stats.count = stats.count.saturating_add(1);
        stats.bytes = stats.bytes.saturating_add(bytes);
        drop(received);

        self.record_duration(
            "receive",
            &topic,
            &consumer_group,
            &backend,
            &status,
            duration_us,
        );
    }

    pub fn set_backlog(&self, topic: &str, consumer_group: &str, backend: &str, value: u64) {
        let key = QueueKey {
            topic: normalize_topic(topic),
            consumer_group: normalize_consumer_group(consumer_group),
            backend: normalize_backend(backend),
        };
        let mut backlog = self.backlog.write().expect("mq metrics lock poisoned");
        backlog.insert(key, value);
    }

    pub fn set_consumer_lag(&self, topic: &str, consumer_group: &str, backend: &str, value: u64) {
        let key = QueueKey {
            topic: normalize_topic(topic),
            consumer_group: normalize_consumer_group(consumer_group),
            backend: normalize_backend(backend),
        };
        let mut lag = self.consumer_lag.write().expect("mq metrics lock poisoned");
        lag.insert(key, value);
    }

    pub fn record_dead_letter(&self, topic: &str, consumer_group: &str, backend: &str) {
        let key = QueueKey {
            topic: normalize_topic(topic),
            consumer_group: normalize_consumer_group(consumer_group),
            backend: normalize_backend(backend),
        };
        let mut dead_letter = self.dead_letter.write().expect("mq metrics lock poisoned");
        *dead_letter.entry(key).or_default() += 1;
    }

    pub fn append_prometheus_metrics(&self, output: &mut String) {
        let sent = self.sent.read().expect("mq metrics lock poisoned");
        let received = self.received.read().expect("mq metrics lock poisoned");
        let durations = self.durations.read().expect("mq metrics lock poisoned");
        let backlog = self.backlog.read().expect("mq metrics lock poisoned");
        let consumer_lag = self.consumer_lag.read().expect("mq metrics lock poisoned");
        let dead_letter = self.dead_letter.read().expect("mq metrics lock poisoned");

        write_help_type(
            output,
            "backend_mq_messages_sent_total",
            "Total backend MQ messages sent by configured topic, backend, and status",
            "counter",
        );
        for (key, stats) in sent.iter() {
            let _ = writeln!(
                output,
                "backend_mq_messages_sent_total{{topic=\"{}\",backend=\"{}\",status=\"{}\"}} {}",
                escape_label_value(&key.topic),
                escape_label_value(&key.backend),
                escape_label_value(&key.status),
                stats.count
            );
        }

        write_help_type(
            output,
            "backend_mq_messages_received_total",
            "Total backend MQ messages received by configured topic, consumer group, backend, and status",
            "counter",
        );
        for (key, stats) in received.iter() {
            let _ = writeln!(
                output,
                "backend_mq_messages_received_total{{topic=\"{}\",consumer_group=\"{}\",backend=\"{}\",status=\"{}\"}} {}",
                escape_label_value(&key.topic),
                escape_label_value(&key.consumer_group),
                escape_label_value(&key.backend),
                escape_label_value(&key.status),
                stats.count
            );
        }

        write_help_type(
            output,
            "backend_mq_operation_duration_seconds",
            "Total backend MQ operation duration by operation, configured topic, consumer group, backend, and status",
            "counter",
        );
        for (key, value) in durations.iter() {
            let _ = writeln!(
                output,
                "backend_mq_operation_duration_seconds{{operation=\"{}\",topic=\"{}\",consumer_group=\"{}\",backend=\"{}\",status=\"{}\"}} {:.6}",
                escape_label_value(&key.operation),
                escape_label_value(&key.topic),
                escape_label_value(&key.consumer_group),
                escape_label_value(&key.backend),
                escape_label_value(&key.status),
                *value as f64 / 1_000_000.0
            );
        }

        write_help_type(
            output,
            "backend_mq_backlog",
            "Current backend MQ backlog by configured topic and consumer group; for Basu this is adapter-reported queue depth, not broker-wide durable lag",
            "gauge",
        );
        for (key, value) in backlog.iter() {
            let _ = writeln!(
                output,
                "backend_mq_backlog{{topic=\"{}\",consumer_group=\"{}\",backend=\"{}\"}} {}",
                escape_label_value(&key.topic),
                escape_label_value(&key.consumer_group),
                escape_label_value(&key.backend),
                value
            );
        }

        write_help_type(
            output,
            "backend_mq_consumer_lag",
            "Current backend MQ consumer lag by configured topic and consumer group",
            "gauge",
        );
        for (key, value) in consumer_lag.iter() {
            let _ = writeln!(
                output,
                "backend_mq_consumer_lag{{topic=\"{}\",consumer_group=\"{}\",backend=\"{}\"}} {}",
                escape_label_value(&key.topic),
                escape_label_value(&key.consumer_group),
                escape_label_value(&key.backend),
                value
            );
        }

        write_help_type(
            output,
            "backend_mq_dead_letter_total",
            "Total backend MQ messages written to dead-letter handling by configured topic and consumer group",
            "counter",
        );
        for (key, value) in dead_letter.iter() {
            let _ = writeln!(
                output,
                "backend_mq_dead_letter_total{{topic=\"{}\",consumer_group=\"{}\",backend=\"{}\"}} {}",
                escape_label_value(&key.topic),
                escape_label_value(&key.consumer_group),
                escape_label_value(&key.backend),
                value
            );
        }
    }

    fn record_duration(
        &self,
        operation: &str,
        topic: &str,
        consumer_group: &str,
        backend: &str,
        status: &str,
        duration_us: u64,
    ) {
        let key = DurationKey {
            operation: normalize_operation(operation),
            topic: topic.to_string(),
            consumer_group: consumer_group.to_string(),
            backend: backend.to_string(),
            status: status.to_string(),
        };
        let mut durations = self.durations.write().expect("mq metrics lock poisoned");
        *durations.entry(key).or_default() = durations
            .get(&key)
            .copied()
            .unwrap_or_default()
            .saturating_add(duration_us);
    }
}

fn write_help_type(output: &mut String, name: &str, help: &str, metric_type: &str) {
    let _ = writeln!(output, "# HELP {} {}", name, help);
    let _ = writeln!(output, "# TYPE {} {}", name, metric_type);
}

fn normalize_topic(value: &str) -> String {
    match value {
        "updates.events" | "im.messages" | "im.push" | "files.events" | "default" => {
            value.to_string()
        }
        _ => "other".to_string(),
    }
}

fn normalize_consumer_group(value: &str) -> String {
    match value {
        "none"
        | "updates-shared-writer"
        | "updates-online-push"
        | "im-delivery"
        | "file-worker"
        | "default" => value.to_string(),
        _ => "other".to_string(),
    }
}

fn normalize_backend(value: &str) -> String {
    match value {
        "kafka" | "nats" | "rabbitmq" | "robustmq" | "basu" | "redis" | "memory" => {
            value.to_string()
        }
        _ => "other".to_string(),
    }
}

fn normalize_status(value: &str) -> String {
    match value {
        "ok" | "error" | "timeout" => value.to_string(),
        _ => "error".to_string(),
    }
}

fn normalize_operation(value: &str) -> String {
    match value {
        "send" | "receive" | "ack" | "nack" | "subscribe" | "health_check" => value.to_string(),
        _ => "other".to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mq_metrics_export_required_backend_mq_series() {
        let metrics = MqObservabilityMetrics::default();

        metrics.record_message_sent("updates.events", "kafka", "ok", 1_500, 512);
        metrics.record_message_received(
            "updates.events",
            "updates-shared-writer",
            "kafka",
            "ok",
            2_000,
            256,
        );
        metrics.set_backlog("updates.events", "updates-shared-writer", "kafka", 11);
        metrics.set_consumer_lag("updates.events", "updates-shared-writer", "kafka", 7);
        metrics.record_dead_letter("updates.events", "updates-shared-writer", "kafka");

        let mut output = String::new();
        metrics.append_prometheus_metrics(&mut output);

        assert!(output.contains(
            "backend_mq_messages_sent_total{topic=\"updates.events\",backend=\"kafka\",status=\"ok\"} 1"
        ));
        assert!(output.contains(
            "backend_mq_messages_received_total{topic=\"updates.events\",consumer_group=\"updates-shared-writer\",backend=\"kafka\",status=\"ok\"} 1"
        ));
        assert!(output.contains(
            "backend_mq_operation_duration_seconds{operation=\"send\",topic=\"updates.events\",consumer_group=\"none\",backend=\"kafka\",status=\"ok\"} 0.001500"
        ));
        assert!(output.contains(
            "backend_mq_operation_duration_seconds{operation=\"receive\",topic=\"updates.events\",consumer_group=\"updates-shared-writer\",backend=\"kafka\",status=\"ok\"} 0.002000"
        ));
        assert!(output.contains(
            "backend_mq_backlog{topic=\"updates.events\",consumer_group=\"updates-shared-writer\",backend=\"kafka\"} 11"
        ));
        assert!(output.contains(
            "backend_mq_consumer_lag{topic=\"updates.events\",consumer_group=\"updates-shared-writer\",backend=\"kafka\"} 7"
        ));
        assert!(output.contains(
            "backend_mq_dead_letter_total{topic=\"updates.events\",consumer_group=\"updates-shared-writer\",backend=\"kafka\"} 1"
        ));
        assert!(output.contains("for Basu this is adapter-reported queue depth"));
    }

    #[test]
    fn mq_metrics_normalize_unbounded_labels() {
        let metrics = MqObservabilityMetrics::default();

        metrics.record_message_sent("tenant-123.topic", "secret-backend", "weird", 1, 8);
        metrics.record_message_received(
            "tenant-123.topic",
            "user-42-group",
            "secret-backend",
            "weird",
            1,
            8,
        );
        metrics.set_backlog("tenant-123.topic", "user-42-group", "secret-backend", 9);

        let mut output = String::new();
        metrics.append_prometheus_metrics(&mut output);

        assert!(output.contains(
            "backend_mq_messages_sent_total{topic=\"other\",backend=\"other\",status=\"error\"} 1"
        ));
        assert!(output.contains(
            "backend_mq_messages_received_total{topic=\"other\",consumer_group=\"other\",backend=\"other\",status=\"error\"} 1"
        ));
        assert!(output.contains(
            "backend_mq_backlog{topic=\"other\",consumer_group=\"other\",backend=\"other\"} 9"
        ));
        assert!(!output.contains("tenant-123"));
        assert!(!output.contains("user-42"));
        assert!(!output.contains("secret-backend"));
    }

    #[test]
    fn mq_metrics_preserve_supported_broker_backend_labels() {
        for backend in ["kafka", "nats", "basu", "robustmq"] {
            let metrics = MqObservabilityMetrics::default();
            metrics.record_message_sent("updates.events", backend, "ok", 1, 8);
            metrics.record_message_received(
                "updates.events",
                "updates-shared-writer",
                backend,
                "ok",
                1,
                8,
            );
            metrics.set_backlog("updates.events", "updates-shared-writer", backend, 3);
            metrics.set_consumer_lag("updates.events", "updates-shared-writer", backend, 2);
            metrics.record_dead_letter("updates.events", "updates-shared-writer", backend);

            let mut output = String::new();
            metrics.append_prometheus_metrics(&mut output);

            assert!(output.contains(&format!(
                "backend_mq_messages_sent_total{{topic=\"updates.events\",backend=\"{backend}\",status=\"ok\"}} 1"
            )));
            assert!(output.contains(&format!(
                "backend_mq_backlog{{topic=\"updates.events\",consumer_group=\"updates-shared-writer\",backend=\"{backend}\"}} 3"
            )));
            assert!(output.contains(&format!(
                "backend_mq_consumer_lag{{topic=\"updates.events\",consumer_group=\"updates-shared-writer\",backend=\"{backend}\"}} 2"
            )));
            assert!(!output.contains("backend=\"other\""));
        }
    }
}
