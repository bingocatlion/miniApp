use std::collections::BTreeMap;
use std::fmt::Write;
use std::sync::RwLock;

use crate::observability::metrics::escape_label_value;
use crate::repository::DevicePushProvider;

#[derive(Default)]
pub struct ImMetrics {
    sent: RwLock<BTreeMap<SentKey, u64>>,
    delivered: RwLock<BTreeMap<DeliveredKey, u64>>,
    failed: RwLock<BTreeMap<FailedKey, u64>>,
    push_credential_invalid: RwLock<BTreeMap<&'static str, u64>>,
    delivery_duration: RwLock<BTreeMap<DeliveryDurationKey, DeliveryDurationStats>>,
    offline_queue_size: RwLock<BTreeMap<OfflineQueueKey, u64>>,
    ordering_pending_messages: RwLock<u64>,
    duplicate_dropped: RwLock<BTreeMap<DuplicateDroppedKey, u64>>,
    permission_denials: RwLock<BTreeMap<PermissionDenialKey, u64>>,
    dialog_operations: RwLock<BTreeMap<DialogOperationKey, u64>>,
    group_operations: RwLock<BTreeMap<GroupOperationKey, u64>>,
    channel_operations: RwLock<BTreeMap<ChannelOperationKey, u64>>,
    participant_lookup_duration:
        RwLock<BTreeMap<ParticipantLookupDurationKey, ParticipantLookupDurationStats>>,
    fanout_recipients: RwLock<BTreeMap<FanoutKey, u64>>,
    fanout_duration: RwLock<BTreeMap<FanoutKey, FanoutDurationStats>>,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct SentKey {
    chat_type: String,
    encrypted: String,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct DeliveredKey {
    delivery_stage: String,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct FailedKey {
    error_class: String,
    delivery_stage: String,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct DeliveryDurationKey {
    chat_type: String,
    delivery_stage: String,
}

#[derive(Debug, Default, Clone)]
struct DeliveryDurationStats {
    count: u64,
    total_us: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct OfflineQueueKey {
    queue: String,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct DuplicateDroppedKey {
    chat_type: String,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct PermissionDenialKey {
    operation: String,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct DialogOperationKey {
    operation: String,
    status: String,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct GroupOperationKey {
    operation: String,
    status: String,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct ChannelOperationKey {
    operation: String,
    status: String,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct ParticipantLookupDurationKey {
    chat_type: String,
    status: String,
}

#[derive(Debug, Default, Clone)]
struct ParticipantLookupDurationStats {
    count: u64,
    total_us: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct FanoutKey {
    chat_type: String,
    status: String,
}

#[derive(Debug, Default, Clone)]
struct FanoutDurationStats {
    count: u64,
    total_us: u64,
}

impl ImMetrics {
    /// Counts an explicit upstream rejection with a bounded provider label.
    pub fn record_push_credential_invalid(&self, provider: DevicePushProvider) {
        let mut counts = self
            .push_credential_invalid
            .write()
            .expect("im metrics lock poisoned");
        let count = counts.entry(provider.as_str()).or_default();
        *count = count.saturating_add(1);
    }

    pub fn record_message_sent(&self, chat_type: &str, encrypted: &str) {
        let key = SentKey {
            chat_type: normalize_chat_type(chat_type),
            encrypted: normalize_bool_label(encrypted),
        };
        let mut sent = self.sent.write().expect("im metrics lock poisoned");
        *sent.entry(key).or_default() += 1;
    }

    pub fn record_message_delivered(&self, delivery_stage: &str) {
        let key = DeliveredKey {
            delivery_stage: normalize_delivery_stage(delivery_stage),
        };
        let mut delivered = self.delivered.write().expect("im metrics lock poisoned");
        *delivered.entry(key).or_default() += 1;
    }

    pub fn record_message_failed(&self, error_class: &str, delivery_stage: &str) {
        let key = FailedKey {
            error_class: normalize_error_class(error_class),
            delivery_stage: normalize_delivery_stage(delivery_stage),
        };
        let mut failed = self.failed.write().expect("im metrics lock poisoned");
        *failed.entry(key).or_default() += 1;
    }

    pub fn record_delivery_duration(
        &self,
        chat_type: &str,
        delivery_stage: &str,
        duration_us: u64,
    ) {
        let key = DeliveryDurationKey {
            chat_type: normalize_chat_type(chat_type),
            delivery_stage: normalize_delivery_stage(delivery_stage),
        };
        let mut durations = self
            .delivery_duration
            .write()
            .expect("im metrics lock poisoned");
        let stats = durations.entry(key).or_default();
        stats.count = stats.count.saturating_add(1);
        stats.total_us = stats.total_us.saturating_add(duration_us);
    }

    pub fn set_offline_queue_size(&self, queue: &str, value: u64) {
        let key = OfflineQueueKey {
            queue: normalize_queue(queue),
        };
        let mut queues = self
            .offline_queue_size
            .write()
            .expect("im metrics lock poisoned");
        queues.insert(key, value);
    }

    pub fn set_ordering_pending_messages(&self, value: u64) {
        let mut pending = self
            .ordering_pending_messages
            .write()
            .expect("im metrics lock poisoned");
        *pending = value;
    }

    pub fn record_duplicate_message_dropped(&self, chat_type: &str) {
        let key = DuplicateDroppedKey {
            chat_type: normalize_chat_type(chat_type),
        };
        let mut dropped = self
            .duplicate_dropped
            .write()
            .expect("im metrics lock poisoned");
        *dropped.entry(key).or_default() += 1;
    }

    pub fn record_permission_denial(&self, operation: &str) {
        let key = PermissionDenialKey {
            operation: normalize_operation(operation),
        };
        let mut denials = self
            .permission_denials
            .write()
            .expect("im metrics lock poisoned");
        *denials.entry(key).or_default() += 1;
    }

    pub fn record_dialog_operation(&self, operation: &str, status: &str) {
        let key = DialogOperationKey {
            operation: normalize_dialog_operation(operation),
            status: normalize_status(status),
        };
        let mut operations = self
            .dialog_operations
            .write()
            .expect("im metrics lock poisoned");
        *operations.entry(key).or_default() += 1;
    }

    pub fn record_group_operation(&self, operation: &str, status: &str) {
        let key = GroupOperationKey {
            operation: normalize_group_operation(operation),
            status: normalize_status(status),
        };
        let mut operations = self
            .group_operations
            .write()
            .expect("im metrics lock poisoned");
        *operations.entry(key).or_default() += 1;
    }

    pub fn record_channel_operation(&self, operation: &str, status: &str) {
        let key = ChannelOperationKey {
            operation: normalize_channel_operation(operation),
            status: normalize_status(status),
        };
        let mut operations = self
            .channel_operations
            .write()
            .expect("im metrics lock poisoned");
        *operations.entry(key).or_default() += 1;
    }

    pub fn record_participant_lookup_duration(
        &self,
        chat_type: &str,
        status: &str,
        duration_us: u64,
    ) {
        let key = ParticipantLookupDurationKey {
            chat_type: normalize_chat_type(chat_type),
            status: normalize_status(status),
        };
        let mut durations = self
            .participant_lookup_duration
            .write()
            .expect("im metrics lock poisoned");
        let stats = durations.entry(key).or_default();
        stats.count = stats.count.saturating_add(1);
        stats.total_us = stats.total_us.saturating_add(duration_us);
    }

    pub fn record_fanout(&self, chat_type: &str, status: &str, recipients: u64, duration_us: u64) {
        let key = FanoutKey {
            chat_type: normalize_chat_type(chat_type),
            status: normalize_status(status),
        };
        let mut recipients_map = self
            .fanout_recipients
            .write()
            .expect("im metrics lock poisoned");
        *recipients_map.entry(key.clone()).or_default() += recipients;
        drop(recipients_map);

        let mut durations = self
            .fanout_duration
            .write()
            .expect("im metrics lock poisoned");
        let stats = durations.entry(key).or_default();
        stats.count = stats.count.saturating_add(1);
        stats.total_us = stats.total_us.saturating_add(duration_us);
    }

    pub fn append_prometheus_metrics(&self, output: &mut String) {
        write_help_type(
            output,
            "mp_im_push_credential_invalid_total",
            "Total upstream push credential rejections by provider",
            "counter",
        );
        for (provider, count) in self
            .push_credential_invalid
            .read()
            .expect("im metrics lock poisoned")
            .iter()
        {
            let _ = writeln!(
                output,
                "mp_im_push_credential_invalid_total{{provider=\"{provider}\"}} {count}"
            );
        }

        let sent = self.sent.read().expect("im metrics lock poisoned");
        let delivered = self.delivered.read().expect("im metrics lock poisoned");
        let failed = self.failed.read().expect("im metrics lock poisoned");
        let delivery_duration = self
            .delivery_duration
            .read()
            .expect("im metrics lock poisoned");
        let offline_queue_size = self
            .offline_queue_size
            .read()
            .expect("im metrics lock poisoned");
        let ordering_pending_messages = *self
            .ordering_pending_messages
            .read()
            .expect("im metrics lock poisoned");
        let duplicate_dropped = self
            .duplicate_dropped
            .read()
            .expect("im metrics lock poisoned");
        let permission_denials = self
            .permission_denials
            .read()
            .expect("im metrics lock poisoned");
        let dialog_operations = self
            .dialog_operations
            .read()
            .expect("im metrics lock poisoned");
        let group_operations = self
            .group_operations
            .read()
            .expect("im metrics lock poisoned");
        let channel_operations = self
            .channel_operations
            .read()
            .expect("im metrics lock poisoned");
        let participant_lookup_duration = self
            .participant_lookup_duration
            .read()
            .expect("im metrics lock poisoned");
        let fanout_recipients = self
            .fanout_recipients
            .read()
            .expect("im metrics lock poisoned");
        let fanout_duration = self
            .fanout_duration
            .read()
            .expect("im metrics lock poisoned");

        write_help_type(
            output,
            "backend_im_messages_sent_total",
            "Total backend IM messages sent by normalized chat type and encryption state",
            "counter",
        );
        for (key, value) in sent.iter() {
            let _ = writeln!(
                output,
                "backend_im_messages_sent_total{{chat_type=\"{}\",encrypted=\"{}\"}} {}",
                escape_label_value(&key.chat_type),
                escape_label_value(&key.encrypted),
                value
            );
        }

        write_help_type(
            output,
            "backend_im_messages_delivered_total",
            "Total backend IM messages delivered by normalized delivery stage",
            "counter",
        );
        for (key, value) in delivered.iter() {
            let _ = writeln!(
                output,
                "backend_im_messages_delivered_total{{delivery_stage=\"{}\"}} {}",
                escape_label_value(&key.delivery_stage),
                value
            );
        }

        write_help_type(
            output,
            "backend_im_messages_failed_total",
            "Total backend IM message delivery failures by normalized error class and stage",
            "counter",
        );
        for (key, value) in failed.iter() {
            let _ = writeln!(
                output,
                "backend_im_messages_failed_total{{error_class=\"{}\",delivery_stage=\"{}\"}} {}",
                escape_label_value(&key.error_class),
                escape_label_value(&key.delivery_stage),
                value
            );
        }

        write_help_type(
            output,
            "backend_im_message_delivery_duration_seconds",
            "Backend IM message delivery duration summary by normalized chat type and stage",
            "histogram",
        );
        for (key, stats) in delivery_duration.iter() {
            let labels = format!(
                "chat_type=\"{}\",delivery_stage=\"{}\"",
                escape_label_value(&key.chat_type),
                escape_label_value(&key.delivery_stage)
            );
            let _ = writeln!(
                output,
                "backend_im_message_delivery_duration_seconds_count{{{}}} {}",
                labels, stats.count
            );
            let _ = writeln!(
                output,
                "backend_im_message_delivery_duration_seconds_sum{{{}}} {:.6}",
                labels,
                stats.total_us as f64 / 1_000_000.0
            );
        }

        write_help_type(
            output,
            "backend_im_offline_queue_size",
            "Current backend IM offline queue size by normalized queue name",
            "gauge",
        );
        for (key, value) in offline_queue_size.iter() {
            let _ = writeln!(
                output,
                "backend_im_offline_queue_size{{queue=\"{}\"}} {}",
                escape_label_value(&key.queue),
                value
            );
        }

        write_help_type(
            output,
            "backend_im_ordering_pending_messages",
            "Current backend IM messages pending ordering",
            "gauge",
        );
        let _ = writeln!(
            output,
            "backend_im_ordering_pending_messages {}",
            ordering_pending_messages
        );

        write_help_type(
            output,
            "backend_im_duplicate_messages_dropped_total",
            "Total backend IM duplicate messages dropped by normalized chat type",
            "counter",
        );
        for (key, value) in duplicate_dropped.iter() {
            let _ = writeln!(
                output,
                "backend_im_duplicate_messages_dropped_total{{chat_type=\"{}\"}} {}",
                escape_label_value(&key.chat_type),
                value
            );
        }

        write_help_type(
            output,
            "backend_im_permission_denials_total",
            "Total backend IM permission denials by normalized operation",
            "counter",
        );
        for (key, value) in permission_denials.iter() {
            let _ = writeln!(
                output,
                "backend_im_permission_denials_total{{operation=\"{}\"}} {}",
                escape_label_value(&key.operation),
                value
            );
        }

        write_help_type(
            output,
            "backend_im_dialog_operations_total",
            "Total backend IM dialog operations by normalized operation and status",
            "counter",
        );
        for (key, value) in dialog_operations.iter() {
            let _ = writeln!(
                output,
                "backend_im_dialog_operations_total{{operation=\"{}\",status=\"{}\"}} {}",
                escape_label_value(&key.operation),
                escape_label_value(&key.status),
                value
            );
        }

        write_help_type(
            output,
            "backend_im_group_operations_total",
            "Total backend IM group operations by normalized operation and status",
            "counter",
        );
        for (key, value) in group_operations.iter() {
            let _ = writeln!(
                output,
                "backend_im_group_operations_total{{operation=\"{}\",status=\"{}\"}} {}",
                escape_label_value(&key.operation),
                escape_label_value(&key.status),
                value
            );
        }

        write_help_type(
            output,
            "backend_im_channel_operations_total",
            "Total backend IM channel operations by normalized operation and status",
            "counter",
        );
        for (key, value) in channel_operations.iter() {
            let _ = writeln!(
                output,
                "backend_im_channel_operations_total{{operation=\"{}\",status=\"{}\"}} {}",
                escape_label_value(&key.operation),
                escape_label_value(&key.status),
                value
            );
        }

        write_help_type(
            output,
            "backend_im_participant_lookup_duration_seconds",
            "Backend IM participant lookup duration summary by normalized chat type and status",
            "histogram",
        );
        for (key, stats) in participant_lookup_duration.iter() {
            let labels = format!(
                "chat_type=\"{}\",status=\"{}\"",
                escape_label_value(&key.chat_type),
                escape_label_value(&key.status)
            );
            let _ = writeln!(
                output,
                "backend_im_participant_lookup_duration_seconds_count{{{}}} {}",
                labels, stats.count
            );
            let _ = writeln!(
                output,
                "backend_im_participant_lookup_duration_seconds_sum{{{}}} {:.6}",
                labels,
                stats.total_us as f64 / 1_000_000.0
            );
        }

        write_help_type(
            output,
            "backend_im_fanout_recipients",
            "Total backend IM fanout recipients by normalized chat type and status",
            "counter",
        );
        for (key, value) in fanout_recipients.iter() {
            let _ = writeln!(
                output,
                "backend_im_fanout_recipients{{chat_type=\"{}\",status=\"{}\"}} {}",
                escape_label_value(&key.chat_type),
                escape_label_value(&key.status),
                value
            );
        }

        write_help_type(
            output,
            "backend_im_fanout_duration_seconds",
            "Backend IM fanout duration summary by normalized chat type and status",
            "histogram",
        );
        for (key, stats) in fanout_duration.iter() {
            let labels = format!(
                "chat_type=\"{}\",status=\"{}\"",
                escape_label_value(&key.chat_type),
                escape_label_value(&key.status)
            );
            let _ = writeln!(
                output,
                "backend_im_fanout_duration_seconds_count{{{}}} {}",
                labels, stats.count
            );
            let _ = writeln!(
                output,
                "backend_im_fanout_duration_seconds_sum{{{}}} {:.6}",
                labels,
                stats.total_us as f64 / 1_000_000.0
            );
        }
    }
}

fn write_help_type(output: &mut String, name: &str, help: &str, metric_type: &str) {
    let _ = writeln!(output, "# HELP {} {}", name, help);
    let _ = writeln!(output, "# TYPE {} {}", name, metric_type);
}

fn normalize_chat_type(value: &str) -> String {
    match value.trim().to_ascii_lowercase().as_str() {
        "dialog" | "private" | "group" | "channel" | "secret" => value.trim().to_ascii_lowercase(),
        _ => "unknown".to_string(),
    }
}

fn normalize_bool_label(value: &str) -> String {
    match value.trim().to_ascii_lowercase().as_str() {
        "true" | "encrypted" | "yes" => "true".to_string(),
        "false" | "plain" | "no" => "false".to_string(),
        _ => "unknown".to_string(),
    }
}

fn normalize_delivery_stage(value: &str) -> String {
    match value.trim().to_ascii_lowercase().as_str() {
        "websocket" | "offline" | "push" | "router" | "updates" | "storage" => {
            value.trim().to_ascii_lowercase()
        }
        _ => "unknown".to_string(),
    }
}

fn normalize_error_class(value: &str) -> String {
    let value = value.trim().to_ascii_lowercase();
    if value.contains("permission") || value.contains("denied") {
        "permission_denied".to_string()
    } else if value.contains("timeout") {
        "timeout".to_string()
    } else if value.contains("queue") {
        "queue_error".to_string()
    } else if value.contains("delivery") {
        "delivery_error".to_string()
    } else {
        "unknown".to_string()
    }
}

fn normalize_queue(value: &str) -> String {
    match value.trim().to_ascii_lowercase().as_str() {
        "offline" | "push" | "retry" => value.trim().to_ascii_lowercase(),
        _ => "unknown".to_string(),
    }
}

fn normalize_operation(value: &str) -> String {
    match value.trim() {
        "messages.sendMessage"
        | "messages.sendEncryptedMessage"
        | "messages.sendMedia"
        | "messages.forwardMessages" => value.trim().to_string(),
        _ => "unknown".to_string(),
    }
}

fn normalize_status(value: &str) -> String {
    match value.trim().to_ascii_lowercase().as_str() {
        "ok" | "error" | "denied" | "not_found" => value.trim().to_ascii_lowercase(),
        _ => "unknown".to_string(),
    }
}

fn normalize_dialog_operation(value: &str) -> String {
    match value.trim().to_ascii_lowercase().as_str() {
        "create" | "update" | "read" | "delete" | "pin" | "unpin" | "reorder" => {
            value.trim().to_ascii_lowercase()
        }
        _ => "unknown".to_string(),
    }
}

fn normalize_group_operation(value: &str) -> String {
    match value.trim().to_ascii_lowercase().as_str() {
        "create" | "update" | "join" | "leave" | "invite" | "kick" | "read" | "delete" => {
            value.trim().to_ascii_lowercase()
        }
        _ => "unknown".to_string(),
    }
}

fn normalize_channel_operation(value: &str) -> String {
    match value.trim().to_ascii_lowercase().as_str() {
        "create" | "update" | "subscribe" | "unsubscribe" | "publish" | "read" | "delete" => {
            value.trim().to_ascii_lowercase()
        }
        _ => "unknown".to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::ImMetrics;

    #[test]
    fn im_metrics_prometheus_output_uses_low_cardinality_labels() {
        let metrics = ImMetrics::default();
        metrics.record_message_sent("user_id=42", "message_id=abc");
        metrics.record_message_delivered("websocket");
        metrics.record_message_failed("timeout for user_id=42", "message_id=abc");
        metrics.record_delivery_duration("private", "websocket", 10_000);
        metrics.set_offline_queue_size("offline", 2);
        metrics.set_ordering_pending_messages(3);
        metrics.record_duplicate_message_dropped("group");
        metrics.record_permission_denial("messages.sendMessage");
        metrics.record_dialog_operation("pin", "ok");
        metrics.record_group_operation("invite", "denied");
        metrics.record_channel_operation("publish", "ok");
        metrics.record_participant_lookup_duration("chat_id=123", "ok", 5_000);
        metrics.record_fanout("group", "ok", 42, 12_000);

        let mut output = String::new();
        metrics.append_prometheus_metrics(&mut output);

        assert!(output.contains("# TYPE backend_im_messages_sent_total counter"));
        assert!(output.contains(
            "backend_im_messages_sent_total{chat_type=\"unknown\",encrypted=\"unknown\"} 1"
        ));
        assert!(output.contains(
            "backend_im_messages_failed_total{error_class=\"timeout\",delivery_stage=\"unknown\"} 1"
        ));
        assert!(output.contains("backend_im_ordering_pending_messages 3"));
        assert!(output
            .contains("backend_im_dialog_operations_total{operation=\"pin\",status=\"ok\"} 1"));
        assert!(output.contains(
            "backend_im_group_operations_total{operation=\"invite\",status=\"denied\"} 1"
        ));
        assert!(output.contains(
            "backend_im_channel_operations_total{operation=\"publish\",status=\"ok\"} 1"
        ));
        assert!(output.contains(
            "backend_im_participant_lookup_duration_seconds_count{chat_type=\"unknown\",status=\"ok\"} 1"
        ));
        assert!(
            output.contains("backend_im_fanout_recipients{chat_type=\"group\",status=\"ok\"} 42")
        );
        assert!(output.contains(
            "backend_im_fanout_duration_seconds_sum{chat_type=\"group\",status=\"ok\"} 0.012000"
        ));
        assert!(!output.contains("user_id"));
        assert!(!output.contains("chat_id"));
        assert!(!output.contains("message_id"));
    }

    #[test]
    fn high_frequency_dynamic_inputs_keep_im_series_bounded() {
        let metrics = ImMetrics::default();

        for index in 0..10_000 {
            let dynamic = format!("user_id={index};chat_id={index};message_id={index}");
            metrics.record_message_sent(&dynamic, &dynamic);
            metrics.record_message_delivered(&dynamic);
            metrics.record_message_failed(&dynamic, &dynamic);
            metrics.record_delivery_duration(&dynamic, &dynamic, index);
            metrics.set_offline_queue_size(&dynamic, index);
            metrics.record_duplicate_message_dropped(&dynamic);
            metrics.record_permission_denial(&dynamic);
            metrics.record_dialog_operation(&dynamic, &dynamic);
            metrics.record_group_operation(&dynamic, &dynamic);
            metrics.record_channel_operation(&dynamic, &dynamic);
            metrics.record_participant_lookup_duration(&dynamic, &dynamic, index);
            metrics.record_fanout(&dynamic, &dynamic, index, index);
        }

        let mut output = String::new();
        metrics.append_prometheus_metrics(&mut output);
        let sample_count = output
            .lines()
            .filter(|line| line.starts_with("backend_im_"))
            .count();

        assert!(
            sample_count <= 32,
            "dynamic inputs created {sample_count} IM series"
        );
        assert!(!output.contains("user_id="));
        assert!(!output.contains("chat_id="));
        assert!(!output.contains("message_id="));
        assert!(!output.contains("user_id=9999"));
        assert!(!output.contains("chat_id=9999"));
        assert!(!output.contains("message_id=9999"));
    }
}
