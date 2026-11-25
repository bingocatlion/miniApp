//! 测试消息ID生成器

use mp_im_protocol::client::ClientMessageIdGenerator;
use mp_im_protocol::server::ServerMessageIdGenerator;

#[tokio::main]
async fn main() {
    println!("╔════════════════════════════════════════════════════════════════╗");
    println!("║          消息ID生成器测试                                      ║");
    println!("╚════════════════════════════════════════════════════════════════╝\n");

    // 测试客户端消息ID生成器
    println!("┌────────────────────────────────────────────────────────────────┐");
    println!("│ 客户端消息ID生成器测试                                         │");
    println!("└────────────────────────────────────────────────────────────────┘\n");

    let client_gen = ClientMessageIdGenerator::new();
    let session_id = 12345;

    println!("生成10个客户端消息ID (session_id={}):", session_id);
    for i in 1..=10 {
        let id = client_gen.next_id(session_id);
        let remainder = id % 4;
        println!(
            "  {}. ID: {} (% 4 = {}) {}",
            i,
            id,
            remainder,
            if remainder != 0 {
                "✓"
            } else {
                "✗ 错误！"
            }
        );
    }

    // 测试服务器消息ID生成器
    println!("\n┌────────────────────────────────────────────────────────────────┐");
    println!("│ 服务器消息ID生成器测试                                         │");
    println!("└────────────────────────────────────────────────────────────────┘\n");

    let server_gen = ServerMessageIdGenerator::with_defaults();

    println!("生成10个服务器消息ID (session_id={}):", session_id);
    for i in 1..=10 {
        let id = server_gen.next_id(session_id).await;
        let remainder = id % 4;
        println!(
            "  {}. ID: {} (% 4 = {}) {}",
            i,
            id,
            remainder,
            if remainder == 0 {
                "✓"
            } else {
                "✗ 错误！"
            }
        );
    }

    // 测试多会话
    println!("\n┌────────────────────────────────────────────────────────────────┐");
    println!("│ 多会话测试                                                     │");
    println!("└────────────────────────────────────────────────────────────────┘\n");

    println!("客户端 - 3个不同会话:");
    for session in [100, 200, 300] {
        let id = client_gen.next_id(session);
        println!("  Session {}: ID = {} (% 4 = {})", session, id, id % 4);
    }

    println!("\n服务器 - 3个不同会话:");
    for session in [100, 200, 300] {
        let id = server_gen.next_id(session).await;
        println!("  Session {}: ID = {} (% 4 = {})", session, id, id % 4);
    }

    // 验证严格递增
    println!("\n┌────────────────────────────────────────────────────────────────┐");
    println!("│ 严格递增验证                                                   │");
    println!("└────────────────────────────────────────────────────────────────┘\n");

    let test_session = 999;
    let mut last_client_id = 0;
    let mut last_server_id = 0;
    let mut client_ok = true;
    let mut server_ok = true;

    for _ in 0..100 {
        let client_id = client_gen.next_id(test_session);
        let server_id = server_gen.next_id(test_session).await;

        if client_id <= last_client_id {
            client_ok = false;
        }
        if server_id <= last_server_id {
            server_ok = false;
        }

        last_client_id = client_id;
        last_server_id = server_id;
    }

    println!(
        "客户端ID严格递增: {}",
        if client_ok {
            "✓ 通过"
        } else {
            "✗ 失败"
        }
    );
    println!(
        "服务器ID严格递增: {}",
        if server_ok {
            "✓ 通过"
        } else {
            "✗ 失败"
        }
    );

    println!("\n╔════════════════════════════════════════════════════════════════╗");
    println!("║                        测试完成                                ║");
    println!("╚════════════════════════════════════════════════════════════════╝");
}
