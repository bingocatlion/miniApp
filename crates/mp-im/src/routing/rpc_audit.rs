#![allow(dead_code)]

//! 网关审计日志
//!
//! 所有 mutating 方法均记录权限/频控/审计记录。设计文档 §13, §14。

use chrono::{DateTime, Utc};
use parking_lot::Mutex;
use serde::Serialize;
use std::collections::VecDeque;
use std::sync::Arc;
use tracing::{info, warn};

/// 审计事件类型
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AuditEventKind {
    /// RPC 方法调用
    RpcCall,
    /// 权限校验失败
    AuthDenied,
    /// 频控拒绝
    RateLimited,
    /// 消息发送
    MessageSend,
    /// 消息编辑
    MessageEdit,
    /// 消息撤回
    MessageDelete,
    /// 加入群/频道
    MemberJoin,
    /// 退出群/频道
    MemberLeave,
    /// 管理操作
    AdminAction,
    /// 举报
    Report,
}

/// 审计记录
#[derive(Debug, Clone, Serialize)]
pub struct AuditEvent {
    pub timestamp: DateTime<Utc>,
    pub user_id: Option<i64>,
    pub device_id: i64,
    pub method_id: i32,
    pub method_name: String,
    pub kind: AuditEventKind,
    /// 目标 peer (chat_id / channel_id)
    pub peer_id: Option<i64>,
    pub success: bool,
    pub error_code: Option<i32>,
    pub latency_ms: Option<u64>,
    pub details: Option<serde_json::Value>,
}

/// 审计日志回调
pub trait AuditSink: Send + Sync {
    fn emit(&self, event: &AuditEvent);
}

/// 简单的内存审计日志（开发/测试用，可替换为数据库或 Quickwit）
pub struct InMemoryAuditSink {
    events: Arc<Mutex<VecDeque<AuditEvent>>>,
    max_size: usize,
}

impl InMemoryAuditSink {
    pub fn new(max_size: usize) -> Self {
        Self {
            events: Arc::new(Mutex::new(VecDeque::with_capacity(max_size))),
            max_size,
        }
    }

    pub fn events(&self) -> Vec<AuditEvent> {
        self.events.lock().iter().cloned().collect()
    }

    pub fn len(&self) -> usize {
        self.events.lock().len()
    }

    pub fn is_empty(&self) -> bool {
        self.events.lock().is_empty()
    }
}

impl AuditSink for InMemoryAuditSink {
    fn emit(&self, event: &AuditEvent) {
        let mut events = self.events.lock();
        if events.len() >= self.max_size {
            events.pop_front();
        }
        events.push_back(event.clone());
    }
}

/// Tracing 审计日志（写到 tracing log）
pub struct TracingAuditSink;

impl AuditSink for TracingAuditSink {
    fn emit(&self, event: &AuditEvent) {
        if event.success {
            info!(
                method_id = event.method_id,
                method_name = %event.method_name,
                kind = ?event.kind,
                latency_ms = ?event.latency_ms,
                "audit: successful RPC call"
            );
        } else {
            warn!(
                method_id = event.method_id,
                method_name = %event.method_name,
                kind = ?event.kind,
                error_code = ?event.error_code,
                "audit: failed RPC call"
            );
        }
    }
}

/// 组合审计日志 sink
pub struct GatewayAuditLogger {
    sinks: Vec<Arc<dyn AuditSink>>,
}

impl GatewayAuditLogger {
    pub fn new() -> Self {
        Self { sinks: Vec::new() }
    }

    pub fn add_sink(&mut self, sink: Arc<dyn AuditSink>) {
        self.sinks.push(sink);
    }

    pub fn emit(&self, event: &AuditEvent) {
        for sink in &self.sinks {
            sink.emit(event);
        }
    }
}

impl Default for GatewayAuditLogger {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_in_memory_audit_sink() {
        let sink = InMemoryAuditSink::new(3);
        assert!(sink.is_empty());

        let event = AuditEvent {
            timestamp: Utc::now(),
            user_id: Some(42),
            device_id: 1,
            method_id: 100,
            method_name: "messages.sendMessage".to_string(),
            kind: AuditEventKind::MessageSend,
            peer_id: Some(1000),
            success: true,
            error_code: None,
            latency_ms: Some(5),
            details: None,
        };

        sink.emit(&event);
        assert_eq!(sink.len(), 1);

        // 测试容量上限
        sink.emit(&event);
        sink.emit(&event);
        sink.emit(&event); // 第4条应淘汰第1条
        assert_eq!(sink.len(), 3);
    }

    #[test]
    fn test_gateway_audit_logger() {
        let sink = Arc::new(InMemoryAuditSink::new(100));
        let mut logger = GatewayAuditLogger::new();
        logger.add_sink(sink.clone());

        let event = AuditEvent {
            timestamp: Utc::now(),
            user_id: None,
            device_id: 0,
            method_id: 200,
            method_name: "auth.sendCode".to_string(),
            kind: AuditEventKind::RpcCall,
            peer_id: None,
            success: false,
            error_code: Some(401),
            latency_ms: None,
            details: None,
        };

        logger.emit(&event);
        assert_eq!(sink.len(), 1);
        assert_eq!(sink.events()[0].error_code, Some(401));
    }
}
