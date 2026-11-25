/*
//! 集成测试 - 验证三层协议架构
//!
//! 测试范围：
//! 1. 基础通信协议 (base.proto) - MessageContainer, Ping/Pong, 加密支持
//! 2. API协议 (api.proto) - ApiRequest/ApiResponse, 方法ID路由
//! 3. 类型协议 (types.proto) - 数据模型，User, Message, Chat, Update

use mp_im_protocol::protocol::{
    api_request, api_response, device_info, encryption_key, message, message_container,
    new_message_update, ping, pong, user, Api, CompressionType, EncryptionKey, Message,
    MessageContainer, Ping, Pong, User,
};
use prost::Message;
use std::time::{SystemTime, UNIX_EPOCH};

// ============================================================================
// 第1层测试：基础通信协议 (base.proto)
// ============================================================================

mod base_protocol_tests {
    use super::*;

    #[test]
    fn test_message_container_creation() {
        let container = MessageContainer {
            container_id: 12345,
            server_timestamp: 1000,
            client_timestamp: 999,
            messages: vec![],
            message_count: 0,
            auth_key_hash: vec![0x00, 0x01, 0x02],
            seq_no: 42,
            encrypted: false,
            compressed: false,
            compression_type: CompressionType::None as i32,
            uncompressed_size: 0,
        };

        assert_eq!(container.container_id, 12345);
        assert_eq!(container.server_timestamp, 1000);
        assert_eq!(container.client_timestamp, 999);
        assert_eq!(container.message_count, 0);
        assert!(!container.encrypted);
        assert!(!container.compressed);
    }

    #[test]
    fn test_message_container_serialization() {
        let mut container = MessageContainer {
            container_id: 100,
            server_timestamp: 2000,
            client_timestamp: 1999,
            messages: vec![],
            message_count: 0,
            auth_key_hash: vec![],
            seq_no: 1,
            encrypted: false,
            compressed: false,
            compression_type: CompressionType::None as i32,
            uncompressed_size: 0,
        };

        // 添加一条Ping消息
        let ping_msg = Message {
            message_id: 1,
            session_id: 100,
            constructor_id: 0x7eff8400, // Ping constructor ID
            timestamp: 1999,
            payload: Some(message::Payload::Ping(Ping { ping_id: 999 })),
        };
        container.messages.push(ping_msg);
        container.message_count = 1;

        // 序列化和反序列化
        let encoded = MessageContainer::encode_to_vec(&container);
        assert!(!encoded.is_empty());

        let decoded = MessageContainer::decode(&encoded[..]).expect("should decode");
        assert_eq!(decoded.container_id, 100);
        assert_eq!(decoded.message_count, 1);
        assert_eq!(decoded.messages.len(), 1);
        assert_eq!(decoded.messages[0].message_id, 1);
    }

    #[test]
    fn test_ping_pong_exchange() {
        // 创建Ping消息
        let ping = Ping { ping_id: 12345 };
        let ping_msg = Message {
            message_id: 1,
            session_id: 100,
            constructor_id: 0x7eff8400,
            timestamp: 1000,
            payload: Some(message::Payload::Ping(ping.clone())),
        };

        assert_eq!(ping.ping_id, 12345);

        // 创建对应的Pong响应
        let pong = Pong { ping_id: ping.ping_id };
        let pong_msg = Message {
            message_id: 2,
            session_id: 100,
            constructor_id: 0x7eff8401,
            timestamp: 1001,
            payload: Some(message::Payload::Pong(pong.clone())),
        };

        assert_eq!(pong.ping_id, 12345);

        // 验证ping_id一致
        if let Some(message::Payload::Ping(p)) = &ping_msg.payload {
            if let Some(message::Payload::Pong(resp)) = &pong_msg.payload {
                assert_eq!(p.ping_id, resp.ping_id);
            }
        }
    }

    #[test]
    fn test_message_container_with_compression() {
        let container = MessageContainer {
            container_id: 200,
            server_timestamp: 3000,
            client_timestamp: 2999,
            messages: vec![],
            message_count: 0,
            auth_key_hash: vec![],
            seq_no: 5,
            encrypted: false,
            compressed: true,
            compression_type: CompressionType::Gzip as i32,
            uncompressed_size: 1024,
        };

        assert!(container.compressed);
        assert_eq!(container.compression_type, CompressionType::Gzip as i32);
        assert_eq!(container.uncompressed_size, 1024);
    }

    #[test]
    fn test_message_container_encryption_flag() {
        let container = MessageContainer {
            container_id: 300,
            server_timestamp: 4000,
            client_timestamp: 3999,
            messages: vec![],
            message_count: 0,
            auth_key_hash: vec![1, 2, 3, 4, 5, 6, 7, 8],
            seq_no: 10,
            encrypted: true,
            compressed: false,
            compression_type: CompressionType::None as i32,
            uncompressed_size: 0,
        };

        assert!(container.encrypted);
        assert!(!container.auth_key_hash.is_empty());
    }

    #[test]
    fn test_device_info_creation() {
        let device = mp_im_protocol::protocol::DeviceInfo {
            device_id: "device-12345".to_string(),
            device_model: "iPhone 14 Pro".to_string(),
            os_version: "17.2".to_string(),
            app_version: "1.0.0".to_string(),
        };

        assert_eq!(device.device_id, "device-12345");
        assert_eq!(device.device_model, "iPhone 14 Pro");
        assert_eq!(device.os_version, "17.2");
        assert_eq!(device.app_version, "1.0.0");
    }
}

// ============================================================================
// 第2层测试：API协议 (api.proto)
// ============================================================================

mod api_protocol_tests {
    use super::*;
    use mp_im_protocol::protocol::{api_method_id, Api, ApiError, ApiRequest, ApiResponse};

    #[test]
    fn test_api_request_creation() {
        let request = ApiRequest {
            request_id: 1001,
            method: "register".to_string(),
            method_id: api_method_id::API_AUTH_REGISTER as i32,
            params: None,
            request_time: 1000,
            timeout: 30,
            app_id: 0,
            invoke_mode: mp_im_protocol::protocol::ApiInvokeModeValue::ApiInvokeModeDefault as i32,
            invoke_layer: 0,
            invoke_scope: None,
        };

        assert_eq!(request.request_id, 1001);
        assert_eq!(request.method, "register");
        assert_eq!(request.method_id, api_method_id::API_AUTH_REGISTER as i32);
        assert_eq!(request.timeout, 30);
    }

    #[test]
    fn test_api_response_success() {
        let response = ApiResponse {
            request_id: 1001,
            method: "register".to_string(),
            response_time: 1100,
            success: true,
            result: Some(api_response::Result::ApiError(ApiError {
                code: 0,
                message: "Success".to_string(),
                details: "User registered successfully".to_string(),
            })),
        };

        assert_eq!(response.request_id, 1001);
        assert!(response.success);
        assert!(response.result.is_some());
    }

    #[test]
    fn test_api_response_error() {
        let response = ApiResponse {
            request_id: 1002,
            method: "login".to_string(),
            response_time: 1200,
            success: false,
            result: Some(api_response::Result::ApiError(ApiError {
                code: 1001,
                message: "Unauthorized".to_string(),
                details: "Invalid credentials".to_string(),
            })),
        };

        assert_eq!(response.request_id, 1002);
        assert!(!response.success);
    }

    #[test]
    fn test_api_request_serialization() {
        let request = ApiRequest {
            request_id: 2001,
            method: "send_message".to_string(),
            method_id: api_method_id::API_MESSAGE_SEND as i32,
            params: None,
            request_time: 2000,
            timeout: 60,
            app_id: 0,
            invoke_mode: mp_im_protocol::protocol::ApiInvokeModeValue::ApiInvokeModeDefault as i32,
            invoke_layer: 0,
            invoke_scope: None,
        };

        let encoded = ApiRequest::encode_to_vec(&request);
        assert!(!encoded.is_empty());

        let decoded = ApiRequest::decode(&encoded[..]).expect("should decode");
        assert_eq!(decoded.request_id, 2001);
        assert_eq!(decoded.method, "send_message");
    }

    #[test]
    fn test_api_method_id_enum() {
        // 验证API方法ID范围
        assert_eq!(api_method_id::API_METHOD_UNKNOWN, 0);

        // 认证方法 (100-199)
        assert!(api_method_id::API_AUTH_REGISTER >= 100);
        assert!(api_method_id::API_AUTH_REGISTER <= 199);

        // 用户方法 (200-299)
        assert!(api_method_id::API_USER_GET_PROFILE >= 200);
        assert!(api_method_id::API_USER_GET_PROFILE <= 299);

        // 消息方法 (300-399)
        assert!(api_method_id::API_MESSAGE_SEND >= 300);
        assert!(api_method_id::API_MESSAGE_SEND <= 399);

        // 聊天方法 (400-499)
        assert!(api_method_id::API_CHAT_CREATE >= 400);
        assert!(api_method_id::API_CHAT_CREATE <= 499);
    }

    #[test]
    fn test_api_request_in_message() {
        let request = ApiRequest {
            request_id: 3001,
            method: "get_profile".to_string(),
            method_id: api_method_id::API_USER_GET_PROFILE as i32,
            params: None,
            request_time: 3000,
            timeout: 30,
            app_id: 0,
            invoke_mode: mp_im_protocol::protocol::ApiInvokeModeValue::ApiInvokeModeDefault as i32,
            invoke_layer: 0,
            invoke_scope: None,
        };

        // 将API请求封装在Message中
        let msg = Message {
            message_id: 100,
            session_id: 1,
            constructor_id: 0x80000001,
            timestamp: 3000,
            payload: Some(message::Payload::ApiRequest(request.clone())),
        };

        assert_eq!(msg.message_id, 100);
        if let Some(message::Payload::ApiRequest(req)) = msg.payload {
            assert_eq!(req.request_id, 3001);
            assert_eq!(req.method, "get_profile");
        }
    }
}

// ============================================================================
// 第3层测试：类型协议 (types.proto)
// ============================================================================

mod type_protocol_tests {
    use super::*;
    use mp_im_protocol::protocol::{
        presence_status, Chat, MessageContent, RegisterRequest, User, UserStatusUpdate,
    };

    #[test]
    fn test_user_creation() {
        let user = User {
            user_id: 101,
            username: "alice".to_string(),
            email: "alice@example.com".to_string(),
            phone: "+1234567890".to_string(),
            avatar_url: "https://example.com/avatar.jpg".to_string(),
            bio: "Hello, I'm Alice".to_string(),
            status: presence_status::ONLINE as i32,
            created_at: 1000,
            updated_at: 1100,
        };

        assert_eq!(user.user_id, 101);
        assert_eq!(user.username, "alice");
        assert_eq!(user.email, "alice@example.com");
        assert_eq!(user.status, presence_status::ONLINE as i32);
    }

    #[test]
    fn test_user_serialization() {
        let user = User {
            user_id: 102,
            username: "bob".to_string(),
            email: "bob@example.com".to_string(),
            phone: "+1987654321".to_string(),
            avatar_url: "".to_string(),
            bio: "".to_string(),
            status: presence_status::AWAY as i32,
            created_at: 2000,
            updated_at: 2100,
        };

        let encoded = User::encode_to_vec(&user);
        assert!(!encoded.is_empty());

        let decoded = User::decode(&encoded[..]).expect("should decode");
        assert_eq!(decoded.user_id, 102);
        assert_eq!(decoded.username, "bob");
        assert_eq!(decoded.status, presence_status::AWAY as i32);
    }

    #[test]
    fn test_message_content_creation() {
        let content = MessageContent {
            message_id: 1001,
            sender_id: 101,
            chat_id: 201,
            text: "Hello, World!".to_string(),
            entities: vec![],
            media: None,
            reply_to: 0,
            created_at: 3000,
            edited_at: 0,
        };

        assert_eq!(content.message_id, 1001);
        assert_eq!(content.sender_id, 101);
        assert_eq!(content.chat_id, 201);
        assert_eq!(content.text, "Hello, World!");
    }

    #[test]
    fn test_message_content_serialization() {
        let content = MessageContent {
            message_id: 1002,
            sender_id: 102,
            chat_id: 202,
            text: "Another message".to_string(),
            entities: vec![],
            media: None,
            reply_to: 1001,
            created_at: 3100,
            edited_at: 3150,
        };

        let encoded = MessageContent::encode_to_vec(&content);
        assert!(!encoded.is_empty());

        let decoded = MessageContent::decode(&encoded[..]).expect("should decode");
        assert_eq!(decoded.message_id, 1002);
        assert_eq!(decoded.sender_id, 102);
        assert_eq!(decoded.reply_to, 1001);
    }

    #[test]
    fn test_chat_creation() {
        let chat = Chat {
            chat_id: 201,
            title: "General Chat".to_string(),
            description: "A general purpose chat".to_string(),
            created_at: 4000,
            updated_at: 4100,
            last_message_id: 1002,
            unread_count: 3,
            is_pinned: false,
        };

        assert_eq!(chat.chat_id, 201);
        assert_eq!(chat.title, "General Chat");
        assert_eq!(chat.last_message_id, 1002);
        assert_eq!(chat.unread_count, 3);
        assert!(!chat.is_pinned);
    }

    #[test]
    fn test_register_request() {
        let register = RegisterRequest {
            username: "newuser".to_string(),
            email: "newuser@example.com".to_string(),
            phone: "+1111111111".to_string(),
            password_hash: "hashed_password".to_string(),
            device_id: "device-001".to_string(),
        };

        assert_eq!(register.username, "newuser");
        assert_eq!(register.email, "newuser@example.com");
    }

    #[test]
    fn test_new_message_update() {
        let update = NewMessageUpdate {
            message_id: 1003,
            sender_id: 103,
            chat_id: 203,
            text: "New message".to_string(),
            created_at: 5000,
        };

        assert_eq!(update.message_id, 1003);
        assert_eq!(update.sender_id, 103);
        assert_eq!(update.text, "New message");
    }

    #[test]
    fn test_user_status_update() {
        let status_update = UserStatusUpdate {
            user_id: 104,
            status: presence_status::DND as i32,
            timestamp: 5100,
        };

        assert_eq!(status_update.user_id, 104);
        assert_eq!(status_update.status, presence_status::DND as i32);
    }

    #[test]
    fn test_presence_status_enum() {
        assert_eq!(presence_status::OFFLINE, 0);
        assert_eq!(presence_status::ONLINE, 1);
        assert_eq!(presence_status::AWAY, 2);
        assert_eq!(presence_status::DND, 3);
    }
}

// ============================================================================
// 集成测试：三层协议交互
// ============================================================================

mod integration_tests {
    use super::*;
    use mp_im_protocol::protocol::{api_method_id, ApiRequest, Update, UpdateList};

    #[test]
    fn test_complete_message_flow() {
        // 1. 创建用户
        let user = User {
            user_id: 201,
            username: "testuser".to_string(),
            email: "test@example.com".to_string(),
            phone: "".to_string(),
            avatar_url: "".to_string(),
            bio: "".to_string(),
            status: 1, // ONLINE
            created_at: 1000,
            updated_at: 1000,
        };

        // 2. 创建消息内容
        let content = MessageContent {
            message_id: 2001,
            sender_id: user.user_id,
            chat_id: 301,
            text: "Integration test message".to_string(),
            entities: vec![],
            media: None,
            reply_to: 0,
            created_at: 2000,
            edited_at: 0,
        };

        // 3. 创建新消息更新
        let new_msg_update = NewMessageUpdate {
            message_id: 2001,
            sender_id: user.user_id,
            chat_id: 301,
            text: content.text.clone(),
            created_at: 2000,
        };

        // 4. 创建Update
        let update = Update {
            update_id: 1,
            pts: 100,
            pts_count: 1,
            constructor_id: 0x10000001, // NEW_MESSAGE_UPDATE
            timestamp: 2000,
            payload: Some(mp_im_protocol::protocol::update::Payload::NewMessageUpdate(
                new_msg_update,
            )),
        };

        // 5. 创建UpdateList
        let update_list = UpdateList {
            list_id: 1,
            pts: 100,
            pts_count: 1,
            updates: vec![update],
            is_finished: true,
            next_seq: 0,
        };

        // 6. 创建消息容器
        let mut container = MessageContainer {
            container_id: 501,
            server_timestamp: 2000,
            client_timestamp: 1999,
            messages: vec![],
            message_count: 0,
            auth_key_hash: vec![],
            seq_no: 1,
            encrypted: false,
            compressed: false,
            compression_type: 0,
            uncompressed_size: 0,
        };

        // 7. 创建消息并添加到容器
        let update_msg = Message {
            message_id: 501,
            session_id: 1,
            constructor_id: 0x10000002,
            timestamp: 2000,
            payload: Some(message::Payload::UpdateList(update_list)),
        };

        container.messages.push(update_msg);
        container.message_count = 1;

        // 验证整个流程
        assert_eq!(container.container_id, 501);
        assert_eq!(container.message_count, 1);
        assert_eq!(container.messages[0].message_id, 501);

        // 验证可以序列化和反序列化
        let encoded = MessageContainer::encode_to_vec(&container);
        assert!(!encoded.is_empty());

        let decoded = MessageContainer::decode(&encoded[..]).expect("should decode");
        assert_eq!(decoded.container_id, 501);
        assert_eq!(decoded.message_count, 1);
    }

    #[test]
    fn test_api_request_response_cycle() {
        // 1. 创建API请求
        let request = ApiRequest {
            request_id: 3001,
            method: "send_message".to_string(),
            method_id: api_method_id::API_MESSAGE_SEND as i32,
            params: None,
            request_time: 3000,
            timeout: 60,
            app_id: 0,
            invoke_mode: mp_im_protocol::protocol::ApiInvokeModeValue::ApiInvokeModeDefault as i32,
            invoke_layer: 0,
            invoke_scope: None,
        };

        // 2. 创建请求消息
        let request_msg = Message {
            message_id: 601,
            session_id: 2,
            constructor_id: 0x20000001,
            timestamp: 3000,
            payload: Some(message::Payload::ApiRequest(request.clone())),
        };

        // 3. 创建API响应
        let response = ApiResponse {
            request_id: 3001,
            method: "send_message".to_string(),
            response_time: 3100,
            success: true,
            result: Some(api_response::Result::ApiError(ApiError {
                code: 0,
                message: "OK".to_string(),
                details: "Message sent successfully".to_string(),
            })),
        };

        // 4. 创建响应消息
        let response_msg = Message {
            message_id: 602,
            session_id: 2,
            constructor_id: 0x20000002,
            timestamp: 3100,
            payload: Some(message::Payload::ApiResponse(response.clone())),
        };

        // 5. 创建消息容器
        let mut container = MessageContainer {
            container_id: 601,
            server_timestamp: 3100,
            client_timestamp: 3099,
            messages: vec![request_msg, response_msg],
            message_count: 2,
            auth_key_hash: vec![],
            seq_no: 2,
            encrypted: false,
            compressed: false,
            compression_type: 0,
            uncompressed_size: 0,
        };

        // 验证API请求-响应配对
        assert_eq!(container.messages.len(), 2);
        assert_eq!(container.message_count, 2);

        // 验证请求ID匹配
        if let Some(message::Payload::ApiRequest(req)) = &container.messages[0].payload {
            if let Some(message::Payload::ApiResponse(resp)) = &container.messages[1].payload {
                assert_eq!(req.request_id, resp.request_id);
                assert_eq!(req.method, resp.method);
                assert!(resp.success);
            }
        }
    }

    #[test]
    fn test_three_layer_message_structure() {
        // 验证三层协议都能在一条消息中表示

        // 第1层：基础通信
        let mut container = MessageContainer {
            container_id: 701,
            server_timestamp: 4000,
            client_timestamp: 3999,
            messages: vec![],
            message_count: 0,
            auth_key_hash: vec![],
            seq_no: 0,
            encrypted: false,
            compressed: false,
            compression_type: 0,
            uncompressed_size: 0,
        };

        // 第2层：API请求
        let api_req = ApiRequest {
            request_id: 4001,
            method: "login".to_string(),
            method_id: api_method_id::API_AUTH_LOGIN as i32,
            params: None,
            request_time: 4000,
            timeout: 30,
            app_id: 0,
            invoke_mode: mp_im_protocol::protocol::ApiInvokeModeValue::ApiInvokeModeDefault as i32,
            invoke_layer: 0,
            invoke_scope: None,
        };

        // 第3层：用户类型
        let user = User {
            user_id: 301,
            username: "loginuser".to_string(),
            email: "login@example.com".to_string(),
            phone: "".to_string(),
            avatar_url: "".to_string(),
            bio: "".to_string(),
            status: 0, // OFFLINE，需要登录
            created_at: 4000,
            updated_at: 4000,
        };

        // 组合：在Message中包含API请求
        let msg = Message {
            message_id: 701,
            session_id: 3,
            constructor_id: 0x30000001,
            timestamp: 4000,
            payload: Some(message::Payload::ApiRequest(api_req)),
        };

        container.messages.push(msg);
        container.message_count = 1;

        // 验证三层都存在
        assert_eq!(container.container_id, 701); // 第1层：容器
        assert_eq!(container.messages[0].message_id, 701); // 第1层：消息ID
        if let Some(message::Payload::ApiRequest(req)) = &container.messages[0].payload {
            assert_eq!(req.method_id, api_method_id::API_AUTH_LOGIN as i32); // 第2层：API
        }

        // 用户类型存在于业务逻辑中
        assert_eq!(user.user_id, 301); // 第3层：类型
    }
}
*/
