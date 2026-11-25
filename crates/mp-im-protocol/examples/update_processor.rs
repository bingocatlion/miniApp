//! Update处理器示例
//!
//! # Feature要求
//! 需要启用 `client` feature:
//! ```bash
//! cargo run --example update_processor --features client
//! ```
//!
//! # 需求验证
//! 本示例验证需求 8.2（提供客户端使用示例）

#[cfg(not(feature = "client"))]
fn main() {
    println!("本示例需要启用 'client' feature");
    println!("运行命令: cargo run --example update_processor --features client");
}

#[cfg(feature = "client")]
use mp_im_protocol::{
    // 客户端模块
    client::{handlers, InMemoryStateManager, StateManager, UpdateProcessor},
    // 共享模块
    message::UpdateBuilder,
};

#[cfg(feature = "client")]
use std::sync::Arc;

#[cfg(feature = "client")]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    println!("=== IM Protocol - Update Processor Example ===\n");

    // 创建状态管理器
    let state_mgr = Arc::new(InMemoryStateManager::new());
    println!("✓ Created InMemoryStateManager");

    // 创建Update处理器
    let mut processor = UpdateProcessor::new(state_mgr.clone());
    println!("✓ Created UpdateProcessor");

    // 注册处理器
    println!("\nRegistering update handlers:");
    processor.register_handler(Box::new(handlers::DefaultNewMessageHandler));
    println!("  ✓ Registered: NewMessageHandler");

    processor.register_handler(Box::new(handlers::MessageAckHandler));
    println!("  ✓ Registered: MessageAckHandler");

    processor.register_handler(Box::new(handlers::UserStatusHandler));
    println!("  ✓ Registered: UserStatusHandler");

    // 创建更新列表
    println!("\nCreating and processing updates...");

    let sender_id: i64 = 1;
    let chat_id: i64 = 2;

    let mut updates = Vec::new();

    // 创建消息更新
    let msg_update = UpdateBuilder::new(1, 100, 1).build_new_message(
        1001,
        sender_id,
        chat_id,
        "Hello".into(),
    )?;
    updates.push(msg_update);
    println!("  ✓ Created NewMessageUpdate");

    // 创建确认更新
    let ack_update = UpdateBuilder::new(2, 101, 1).build_message_ack(vec![1001], 2)?;
    updates.push(ack_update);
    println!("  ✓ Created MessageAckUpdate");

    // 创建用户状态更新
    let status_update = UpdateBuilder::new(3, 102, 1).build_user_status(1, 1)?;
    updates.push(status_update);
    println!("  ✓ Created UserStatusUpdate");

    // 处理所有更新
    println!("\nProcessing updates:");
    processor.process_updates(updates)?;
    println!("  ✓ All updates processed");

    // 显示处理器统计
    let stats = processor.stats();
    println!("\nProcessor Statistics:");
    println!("  - Registered handlers: {}", stats.handlers_count);

    // 验证状态
    println!("\nVerifying state persistence:");
    if let Some(pts_data) = state_mgr.load_state("last_pts")? {
        let pts = i64::from_le_bytes(pts_data.try_into().expect("Invalid PTS data"));
        println!("  ✓ Saved last PTS: {}", pts);
    }

    // 测试重复检测
    println!("\nTesting duplicate detection:");
    let dup_update = UpdateBuilder::new(1, 103, 1) // 相同的update_id
        .build_new_message(2001, 3, 4, "Duplicate".into())?;

    match processor.process_updates(vec![dup_update]) {
        Err(e) => println!("  ✓ Correctly detected duplicate: {}", e),
        Ok(_) => println!("  ✗ Failed to detect duplicate"),
    }

    println!("\n=== Example completed successfully ===");
    Ok(())
}
