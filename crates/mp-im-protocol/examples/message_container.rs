//! 消息容器示例
//!
//! # Feature要求
//! 需要启用 `server` feature:
//! ```bash
//! cargo run --example message_container --features server
//! ```
//!
//! # 需求验证
//! 本示例验证需求 8.3（提供服务器使用示例）

#[cfg(not(feature = "server"))]
fn main() {
    println!("本示例需要启用 'server' feature");
    println!("运行命令: cargo run --example message_container --features server");
}

#[cfg(feature = "server")]
use mp_im_protocol::{
    // 共享模块
    codec::MessageCodec,
    message::UpdateBuilder,
    // 服务器模块
    server::MessageContainerManager,
};

#[cfg(feature = "server")]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    println!("=== IM Protocol - Message Container Example ===\n");

    // 创建消息容器管理器
    let mut container_mgr = MessageContainerManager::new(5, 1000);
    println!("✓ Created MessageContainerManager (batch_size=5)");

    // 创建多个更新消息
    let sender_id: i64 = 1;
    let chat_id: i64 = 2;

    println!("\nAdding 5 messages to container...");
    for i in 0..5 {
        let update = UpdateBuilder::new(i + 1, 100 + i, 1).build_new_message(
            1000 + i,
            sender_id,
            chat_id,
            format!("Message #{}", i + 1),
        )?;

        if let Some(container) = container_mgr.add_update(update) {
            println!(
                "  ✓ Container flushed: {} messages",
                container.message_count
            );
        } else {
            println!("  ✓ Added message {}", i + 1);
        }
    }

    // 刷新剩余消息
    if let Some(container) = container_mgr.flush() {
        println!("\n✓ Final flush: {} messages", container.message_count);

        // 编码容器
        let codec = MessageCodec::new(1024 * 1024, 1024);
        let encoded = codec.encode_container(&container)?;
        println!("  - Encoded size: {} bytes", encoded.len());

        // 尝试解码
        let decoded = codec.decode_container(&encoded)?;
        println!("  - Decoded: {} messages", decoded.message_count);
        println!("  - Container ID: {}", decoded.container_id);

        // 验证消息数量
        assert_eq!(encoded.len() > 0, true);
        assert_eq!(decoded.message_count, container.message_count);

        println!("\n✓ Round-trip encoding/decoding successful!");
    }

    // 显示容器统计信息
    let stats = container_mgr.stats();
    println!("\nContainer Statistics:");
    println!("  - Pending updates: {}", stats.pending_updates_count);
    println!("  - Next message ID: {}", stats.next_message_id);
    println!("  - Next container ID: {}", stats.next_container_id);

    println!("\n=== Example completed successfully ===");
    Ok(())
}
