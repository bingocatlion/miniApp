//! MQ 集成测试
//!
//! 这些测试需要真实的服务器运行。如果服务器不可用，测试会快速跳过。

#![allow(unused_imports, dead_code)]

use futures_util::StreamExt;
use std::time::Duration;
use tokio::time::timeout;

/// 连接超时时间（秒）
const CONNECT_TIMEOUT_SECS: u64 = 3;
/// 操作超时时间（秒）  
const OP_TIMEOUT_SECS: u64 = 2;
