//! 客户端Update处理器
//!
//! 处理从服务器接收的UK Updates消息

use crate::error::ProtocolResult;
use crate::protocol::UkUpdates;
use std::collections::HashMap;
use std::sync::Arc;

/// Update处理器回调trait
pub trait UpdateHandler: Send + Sync {
    fn handle(&self, updates: &UkUpdates) -> ProtocolResult<()>;
}

/// 状态管理器trait
pub trait StateManager: Send + Sync {
    fn save_state(&self, state_key: &str, data: Vec<u8>) -> ProtocolResult<()>;
    fn load_state(&self, state_key: &str) -> ProtocolResult<Option<Vec<u8>>>;
    fn delete_state(&self, state_key: &str) -> ProtocolResult<()>;
}

/// Update处理器
pub struct UpdateProcessor<S: StateManager> {
    handlers: Vec<Box<dyn UpdateHandler>>,
    state_manager: Arc<S>,
}

impl<S: StateManager> UpdateProcessor<S> {
    pub fn new(state_manager: Arc<S>) -> Self {
        Self {
            handlers: Vec::new(),
            state_manager,
        }
    }

    /// 注册Update处理器
    pub fn register_handler(&mut self, handler: Box<dyn UpdateHandler>) {
        self.handlers.push(handler);
    }

    /// 处理Updates序列
    pub fn process_updates(&mut self, updates: Vec<UkUpdates>) -> ProtocolResult<()> {
        for update in updates {
            self.dispatch_update(&update)?;
        }
        Ok(())
    }

    /// 处理单个Updates
    pub fn process_update_list(&mut self, updates: UkUpdates) -> ProtocolResult<()> {
        self.process_updates(vec![updates])
    }

    /// 分发单个Updates到相应的处理器
    fn dispatch_update(&self, update: &UkUpdates) -> ProtocolResult<()> {
        for handler in &self.handlers {
            handler.handle(update)?;
        }
        Ok(())
    }

    /// 获取处理器统计信息
    pub fn stats(&self) -> UpdateProcessorStats {
        UpdateProcessorStats {
            handlers_count: self.handlers.len(),
        }
    }

    /// 暴露状态管理器（保留接口）
    pub fn state_manager(&self) -> Arc<S> {
        self.state_manager.clone()
    }
}

#[derive(Debug, Clone)]
pub struct UpdateProcessorStats {
    pub handlers_count: usize,
}

/// 内存状态管理器（用于测试和示例）
pub struct InMemoryStateManager {
    state: Arc<crate::lock::Mutex<HashMap<String, Vec<u8>>>>,
}

impl InMemoryStateManager {
    pub fn new() -> Self {
        Self {
            state: Arc::new(crate::lock::Mutex::new(HashMap::new())),
        }
    }
}

impl Default for InMemoryStateManager {
    fn default() -> Self {
        Self::new()
    }
}

impl StateManager for InMemoryStateManager {
    fn save_state(&self, state_key: &str, data: Vec<u8>) -> ProtocolResult<()> {
        self.state.lock().insert(state_key.to_string(), data);
        Ok(())
    }

    fn load_state(&self, state_key: &str) -> ProtocolResult<Option<Vec<u8>>> {
        Ok(self.state.lock().get(state_key).cloned())
    }

    fn delete_state(&self, state_key: &str) -> ProtocolResult<()> {
        self.state.lock().remove(state_key);
        Ok(())
    }
}

/// Update处理器模块
pub mod handlers {
    use super::*;

    /// 默认的新消息处理器
    pub struct DefaultNewMessageHandler;

    impl UpdateHandler for DefaultNewMessageHandler {
        fn handle(&self, _update: &UkUpdates) -> ProtocolResult<()> {
            Ok(())
        }
    }

    /// 消息确认处理器
    pub struct MessageAckHandler;

    impl UpdateHandler for MessageAckHandler {
        fn handle(&self, _update: &UkUpdates) -> ProtocolResult<()> {
            Ok(())
        }
    }

    /// 用户状态处理器
    pub struct UserStatusHandler;

    impl UpdateHandler for UserStatusHandler {
        fn handle(&self, _update: &UkUpdates) -> ProtocolResult<()> {
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TestUpdateHandler;

    impl UpdateHandler for TestUpdateHandler {
        fn handle(&self, _update: &UkUpdates) -> ProtocolResult<()> {
            Ok(())
        }
    }

    #[test]
    fn test_register_handler() {
        let state_manager = Arc::new(InMemoryStateManager::new());
        let mut processor = UpdateProcessor::new(state_manager);
        processor.register_handler(Box::new(TestUpdateHandler));
        assert_eq!(processor.stats().handlers_count, 1);
    }

    #[test]
    fn test_process_updates() {
        let state_manager = Arc::new(InMemoryStateManager::new());
        let mut processor = UpdateProcessor::new(state_manager);
        processor.register_handler(Box::new(TestUpdateHandler));
        let updates = UkUpdates { kind: None };
        assert!(processor.process_updates(vec![updates]).is_ok());
    }
}
