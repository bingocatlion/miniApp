//! 设备推送 token 存储。
//!
//! 管理设备的 FCM/APNS 推送 token，用于离线推送投递。

use dashmap::DashMap;
use serde::{Deserialize, Serialize};

/// 推送平台标识
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PushPlatform {
    /// Firebase Cloud Messaging (Android)
    Fcm,
    /// Apple Push Notification Service (iOS)
    Apns,
}

impl PushPlatform {
    /// 平台名称
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Fcm => "fcm",
            Self::Apns => "apns",
        }
    }
}

/// 设备推送 token 记录
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeviceToken {
    /// 应用 ID
    pub app_id: i64,
    /// 用户 ID
    pub user_id: i64,
    /// 设备 ID
    pub device_id: i64,
    /// 推送平台
    pub platform: PushPlatform,
    /// 设备推送 token
    pub token: String,
    /// 注册时间（Unix 时间戳秒）
    pub registered_at: i64,
}

/// 复合键：(app_id, user_id, device_id)
type DeviceKey = (i64, i64, i64);

/// 设备推送 token 存储 trait。
///
/// 生产环境应使用数据库实现；测试和开发环境可使用内存实现。
pub trait DeviceTokenStore: Send + Sync + std::fmt::Debug {
    /// 注册或更新设备推送 token
    fn upsert_token(&self, token: DeviceToken);

    /// 移除设备推送 token
    fn remove_token(&self, app_id: i64, user_id: i64, device_id: i64);

    /// 获取指定设备的推送 token
    fn get_token(&self, app_id: i64, user_id: i64, device_id: i64) -> Option<DeviceToken>;

    /// 获取用户所有设备的推送 token
    fn get_tokens_for_user(&self, app_id: i64, user_id: i64) -> Vec<DeviceToken>;

    /// 移除用户所有设备的推送 token
    fn remove_tokens_for_user(&self, app_id: i64, user_id: i64);
}

/// 内存实现的设备 token 存储（用于开发和测试）
#[derive(Debug, Default)]
pub struct InMemoryDeviceTokenStore {
    tokens: DashMap<DeviceKey, DeviceToken>,
}

impl InMemoryDeviceTokenStore {
    pub fn new() -> Self {
        Self {
            tokens: DashMap::new(),
        }
    }
}

impl DeviceTokenStore for InMemoryDeviceTokenStore {
    fn upsert_token(&self, token: DeviceToken) {
        let key = (token.app_id, token.user_id, token.device_id);
        log::debug!(
            "device token upsert: app_id={}, user_id={}, device_id={}, platform={:?}",
            token.app_id,
            token.user_id,
            token.device_id,
            token.platform,
        );
        self.tokens.insert(key, token);
    }

    fn remove_token(&self, app_id: i64, user_id: i64, device_id: i64) {
        self.tokens.remove(&(app_id, user_id, device_id));
    }

    fn get_token(&self, app_id: i64, user_id: i64, device_id: i64) -> Option<DeviceToken> {
        self.tokens
            .get(&(app_id, user_id, device_id))
            .map(|v| v.clone())
    }

    fn get_tokens_for_user(&self, app_id: i64, user_id: i64) -> Vec<DeviceToken> {
        self.tokens
            .iter()
            .filter(|entry| {
                let key = entry.key();
                key.0 == app_id && key.1 == user_id
            })
            .map(|entry| entry.value().clone())
            .collect()
    }

    fn remove_tokens_for_user(&self, app_id: i64, user_id: i64) {
        let keys_to_remove: Vec<DeviceKey> = self
            .tokens
            .iter()
            .filter(|entry| {
                let key = entry.key();
                key.0 == app_id && key.1 == user_id
            })
            .map(|entry| *entry.key())
            .collect();
        for key in keys_to_remove {
            self.tokens.remove(&key);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_token(app_id: i64, user_id: i64, device_id: i64) -> DeviceToken {
        DeviceToken {
            app_id,
            user_id,
            device_id,
            platform: PushPlatform::Fcm,
            token: format!("token-{app_id}-{user_id}-{device_id}"),
            registered_at: 1700000000,
        }
    }

    #[test]
    fn upsert_and_get_token() {
        let store = InMemoryDeviceTokenStore::new();
        store.upsert_token(make_token(1, 100, 1));
        let token = store.get_token(1, 100, 1);
        assert!(token.is_some());
        assert_eq!(token.unwrap().token, "token-1-100-1");
    }

    #[test]
    fn get_nonexistent_token_returns_none() {
        let store = InMemoryDeviceTokenStore::new();
        assert!(store.get_token(1, 999, 1).is_none());
    }

    #[test]
    fn upsert_overwrites_existing_token() {
        let store = InMemoryDeviceTokenStore::new();
        store.upsert_token(make_token(1, 100, 1));

        let mut updated = make_token(1, 100, 1);
        updated.token = "new-token".to_string();
        updated.platform = PushPlatform::Apns;
        store.upsert_token(updated);

        let token = store.get_token(1, 100, 1).unwrap();
        assert_eq!(token.token, "new-token");
        assert_eq!(token.platform, PushPlatform::Apns);
    }

    #[test]
    fn remove_token() {
        let store = InMemoryDeviceTokenStore::new();
        store.upsert_token(make_token(1, 100, 1));
        store.remove_token(1, 100, 1);
        assert!(store.get_token(1, 100, 1).is_none());
    }

    #[test]
    fn get_tokens_for_user_filters_correctly() {
        let store = InMemoryDeviceTokenStore::new();
        store.upsert_token(make_token(1, 100, 1));
        store.upsert_token(make_token(1, 100, 2));
        store.upsert_token(make_token(1, 200, 1)); // 不同用户
        store.upsert_token(make_token(2, 100, 1)); // 不同 app

        let tokens = store.get_tokens_for_user(1, 100);
        assert_eq!(tokens.len(), 2);
        assert!(tokens.iter().all(|t| t.app_id == 1 && t.user_id == 100));
    }

    #[test]
    fn remove_tokens_for_user() {
        let store = InMemoryDeviceTokenStore::new();
        store.upsert_token(make_token(1, 100, 1));
        store.upsert_token(make_token(1, 100, 2));
        store.upsert_token(make_token(1, 200, 1));

        store.remove_tokens_for_user(1, 100);
        assert!(store.get_token(1, 100, 1).is_none());
        assert!(store.get_token(1, 100, 2).is_none());
        assert!(
            store.get_token(1, 200, 1).is_some(),
            "other user's token should survive"
        );
    }
}
