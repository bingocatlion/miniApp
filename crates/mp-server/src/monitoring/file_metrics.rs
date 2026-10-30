use std::collections::BTreeMap;
use std::fmt::Write;
use std::sync::RwLock;

use crate::observability::metrics::escape_label_value;

#[derive(Default)]
pub struct FileMetrics {
    operations: RwLock<BTreeMap<OperationKey, OperationStats>>,
    bytes: RwLock<BTreeMap<DirectionKey, u64>>,
    multipart_parts: RwLock<BTreeMap<OperationKey, u64>>,
    multipart_inflight: RwLock<BTreeMap<MultipartInflightKey, u64>>,
    instant_upload: RwLock<BTreeMap<InstantUploadKey, u64>>,
    encrypted: RwLock<BTreeMap<EncryptedKey, u64>>,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct OperationKey {
    operation: String,
    status: String,
}

#[derive(Debug, Default, Clone)]
struct OperationStats {
    count: u64,
    total_us: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct DirectionKey {
    direction: String,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct MultipartInflightKey {
    operation: String,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct InstantUploadKey {
    result: String,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct EncryptedKey {
    operation: String,
    encrypted: String,
}

impl FileMetrics {
    pub fn record_operation(&self, operation: &str, status: &str, duration_us: u64) {
        let key = OperationKey {
            operation: normalize_operation(operation),
            status: normalize_status(status),
        };
        let mut operations = self.operations.write().expect("file metrics lock poisoned");
        let stats = operations.entry(key).or_default();
        stats.count = stats.count.saturating_add(1);
        stats.total_us = stats.total_us.saturating_add(duration_us);
    }

    pub fn record_bytes(&self, direction: &str, bytes: u64) {
        let key = DirectionKey {
            direction: normalize_direction(direction),
        };
        let mut totals = self.bytes.write().expect("file metrics lock poisoned");
        let total = totals.entry(key).or_default();
        *total = total.saturating_add(bytes);
    }

    pub fn record_multipart_part(&self, operation: &str, status: &str) {
        let key = OperationKey {
            operation: normalize_multipart_operation(operation),
            status: normalize_status(status),
        };
        let mut parts = self
            .multipart_parts
            .write()
            .expect("file metrics lock poisoned");
        *parts.entry(key).or_default() += 1;
    }

    pub fn set_multipart_inflight(&self, operation: &str, value: u64) {
        let key = MultipartInflightKey {
            operation: normalize_multipart_operation(operation),
        };
        let mut inflight = self
            .multipart_inflight
            .write()
            .expect("file metrics lock poisoned");
        inflight.insert(key, value);
    }

    pub fn record_instant_upload(&self, result: &str) {
        let key = InstantUploadKey {
            result: normalize_instant_upload_result(result),
        };
        let mut instant_upload = self
            .instant_upload
            .write()
            .expect("file metrics lock poisoned");
        *instant_upload.entry(key).or_default() += 1;
    }

    pub fn record_encrypted(&self, operation: &str, encrypted: &str) {
        let key = EncryptedKey {
            operation: normalize_operation(operation),
            encrypted: normalize_encrypted(encrypted),
        };
        let mut encrypted_metrics = self.encrypted.write().expect("file metrics lock poisoned");
        *encrypted_metrics.entry(key).or_default() += 1;
    }

    pub fn append_prometheus_metrics(&self, output: &mut String) {
        let operations = self.operations.read().expect("file metrics lock poisoned");
        let bytes = self.bytes.read().expect("file metrics lock poisoned");
        let multipart_parts = self
            .multipart_parts
            .read()
            .expect("file metrics lock poisoned");
        let multipart_inflight = self
            .multipart_inflight
            .read()
            .expect("file metrics lock poisoned");
        let instant_upload = self
            .instant_upload
            .read()
            .expect("file metrics lock poisoned");
        let encrypted = self.encrypted.read().expect("file metrics lock poisoned");

        write_help_type(
            output,
            "backend_file_operations_total",
            "Total backend file operations by normalized operation and status",
            "counter",
        );
        for (key, stats) in operations.iter() {
            let _ = writeln!(
                output,
                "backend_file_operations_total{{operation=\"{}\",status=\"{}\"}} {}",
                escape_label_value(&key.operation),
                escape_label_value(&key.status),
                stats.count
            );
        }

        write_help_type(
            output,
            "backend_file_operation_duration_seconds",
            "Backend file operation duration by normalized operation and status",
            "histogram",
        );
        for (key, stats) in operations.iter() {
            let labels = format!(
                "operation=\"{}\",status=\"{}\"",
                escape_label_value(&key.operation),
                escape_label_value(&key.status)
            );
            let _ = writeln!(
                output,
                "backend_file_operation_duration_seconds_count{{{}}} {}",
                labels, stats.count
            );
            let _ = writeln!(
                output,
                "backend_file_operation_duration_seconds_sum{{{}}} {:.6}",
                labels,
                stats.total_us as f64 / 1_000_000.0
            );
        }

        write_help_type(
            output,
            "backend_file_bytes_total",
            "Total backend file bytes by upload or download direction",
            "counter",
        );
        for (key, value) in bytes.iter() {
            let _ = writeln!(
                output,
                "backend_file_bytes_total{{direction=\"{}\"}} {}",
                escape_label_value(&key.direction),
                value
            );
        }

        write_help_type(
            output,
            "backend_file_multipart_parts_total",
            "Total backend multipart file parts by operation and status",
            "counter",
        );
        for (key, value) in multipart_parts.iter() {
            let _ = writeln!(
                output,
                "backend_file_multipart_parts_total{{operation=\"{}\",status=\"{}\"}} {}",
                escape_label_value(&key.operation),
                escape_label_value(&key.status),
                value
            );
        }

        write_help_type(
            output,
            "backend_file_multipart_inflight",
            "Current backend multipart file operations in flight",
            "gauge",
        );
        for (key, value) in multipart_inflight.iter() {
            let _ = writeln!(
                output,
                "backend_file_multipart_inflight{{operation=\"{}\"}} {}",
                escape_label_value(&key.operation),
                value
            );
        }

        write_help_type(
            output,
            "backend_file_instant_upload_total",
            "Total backend instant upload outcomes",
            "counter",
        );
        for (key, value) in instant_upload.iter() {
            let _ = writeln!(
                output,
                "backend_file_instant_upload_total{{result=\"{}\"}} {}",
                escape_label_value(&key.result),
                value
            );
        }

        write_help_type(
            output,
            "backend_file_encrypted_total",
            "Total backend encrypted file operations by normalized operation",
            "counter",
        );
        for (key, value) in encrypted.iter() {
            let _ = writeln!(
                output,
                "backend_file_encrypted_total{{operation=\"{}\",encrypted=\"{}\"}} {}",
                escape_label_value(&key.operation),
                escape_label_value(&key.encrypted),
                value
            );
        }
    }
}

fn write_help_type(output: &mut String, name: &str, help: &str, metric_type: &str) {
    let _ = writeln!(output, "# HELP {} {}", name, help);
    let _ = writeln!(output, "# TYPE {} {}", name, metric_type);
}

fn normalize_operation(value: &str) -> String {
    match value.trim().to_ascii_lowercase().as_str() {
        "upload" | "download" | "multipart_init" | "multipart_upload" | "multipart_complete"
        | "multipart_abort" | "presigned_upload" | "presigned_download" | "confirm_upload"
        | "confirm_multipart" => value.trim().to_ascii_lowercase(),
        "multipartinit" => "multipart_init".to_string(),
        "multipartuploadpart" | "multipart_upload_part" => "multipart_upload".to_string(),
        "multipartcomplete" => "multipart_complete".to_string(),
        "multipartabort" => "multipart_abort".to_string(),
        "presignedupload" => "presigned_upload".to_string(),
        "presigneddownload" => "presigned_download".to_string(),
        "confirm" | "confirmupload" => "confirm_upload".to_string(),
        "confirmmultipart" => "confirm_multipart".to_string(),
        _ => "unknown".to_string(),
    }
}

fn normalize_multipart_operation(value: &str) -> String {
    match normalize_operation(value).as_str() {
        "multipart_init" | "multipart_upload" | "multipart_complete" | "multipart_abort" => {
            normalize_operation(value)
        }
        "upload" | "download" => value.trim().to_ascii_lowercase(),
        _ => "unknown".to_string(),
    }
}

fn normalize_status(value: &str) -> String {
    match value.trim().to_ascii_lowercase().as_str() {
        "ok" | "error" | "cancelled" | "rejected" => value.trim().to_ascii_lowercase(),
        "success" => "ok".to_string(),
        "failed" | "failure" => "error".to_string(),
        _ => "unknown".to_string(),
    }
}

fn normalize_direction(value: &str) -> String {
    match value.trim().to_ascii_lowercase().as_str() {
        "upload" | "download" => value.trim().to_ascii_lowercase(),
        "in" | "ingress" => "upload".to_string(),
        "out" | "egress" => "download".to_string(),
        _ => "unknown".to_string(),
    }
}

fn normalize_instant_upload_result(value: &str) -> String {
    match value.trim().to_ascii_lowercase().as_str() {
        "hit" | "miss" | "error" => value.trim().to_ascii_lowercase(),
        "success" | "ok" => "hit".to_string(),
        "failed" | "failure" => "error".to_string(),
        _ => "unknown".to_string(),
    }
}

fn normalize_encrypted(value: &str) -> String {
    match value.trim().to_ascii_lowercase().as_str() {
        "true" | "encrypted" | "yes" | "1" => "true".to_string(),
        "false" | "plain" | "no" | "0" => "false".to_string(),
        _ => "unknown".to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::FileMetrics;

    #[test]
    fn file_metrics_prometheus_output_uses_low_cardinality_labels() {
        let metrics = FileMetrics::default();
        metrics.record_operation("multipartUploadPart", "success", 11_000);
        metrics.record_bytes("egress", 512);
        metrics.record_multipart_part("multipartUploadPart", "failed");
        metrics.set_multipart_inflight("multipartUploadPart", 3);
        metrics.record_instant_upload("success");
        metrics.record_encrypted("upload", "encrypted");

        let mut output = String::new();
        metrics.append_prometheus_metrics(&mut output);

        assert!(output.contains(
            "backend_file_operations_total{operation=\"multipart_upload\",status=\"ok\"} 1"
        ));
        assert!(output.contains(
            "backend_file_operation_duration_seconds_sum{operation=\"multipart_upload\",status=\"ok\"} 0.011000"
        ));
        assert!(output.contains("backend_file_bytes_total{direction=\"download\"} 512"));
        assert!(output.contains(
            "backend_file_multipart_parts_total{operation=\"multipart_upload\",status=\"error\"} 1"
        ));
        assert!(
            output.contains("backend_file_multipart_inflight{operation=\"multipart_upload\"} 3")
        );
        assert!(output.contains("backend_file_instant_upload_total{result=\"hit\"} 1"));
        assert!(output
            .contains("backend_file_encrypted_total{operation=\"upload\",encrypted=\"true\"} 1"));
        assert!(!output.contains("filename"));
        assert!(!output.contains("file_id"));
        assert!(!output.contains("storage_path"));
    }
}
