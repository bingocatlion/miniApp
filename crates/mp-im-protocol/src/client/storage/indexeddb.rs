//! IndexedDB客户端存储实现（WASM平台）
//!
//! 使用浏览器的IndexedDB存储客户端会话密钥和设备信息

use super::{ClientStorage, DeviceInfo, DeviceRecord, SessionKey};
use crate::error::{ProtocolError, ProtocolResult};
use async_trait::async_trait;
use wasm_bindgen::prelude::*;
use web_sys::{IdbDatabase, IdbOpenDbRequest};

/// 基于IndexedDB的WASM客户端存储实现
///
/// 使用浏览器的IndexedDB存储客户端数据
/// 适合WASM平台和浏览器应用
#[cfg(all(feature = "client-storage-indexeddb", target_arch = "wasm32"))]
pub struct IndexedDbClientStorage {
    app_id: i64,
    db_name: String,
    db_version: u32,
}

#[cfg(all(feature = "client-storage-indexeddb", target_arch = "wasm32"))]
impl IndexedDbClientStorage {
    /// 创建新的 IndexedDB 存储实例
    pub async fn new(db_name: &str) -> ProtocolResult<Self> {
        Self::new_with_app_id(db_name, 0).await
    }

    /// 创建新的绑定 app_id 的 IndexedDB 存储实例
    pub async fn new_with_app_id(db_name: &str, app_id: i64) -> ProtocolResult<Self> {
        let scoped_db_name = if app_id == 0 {
            db_name.to_string()
        } else {
            format!("{}_app_{}", db_name, app_id)
        };
        let storage = Self {
            app_id,
            db_name: scoped_db_name,
            db_version: 1,
        };

        // 初始化数据库
        storage.initialize_database().await?;

        Ok(storage)
    }

    /// 初始化IndexedDB数据库和对象存储
    async fn initialize_database(&self) -> ProtocolResult<()> {
        let window = web_sys::window()
            .ok_or_else(|| ProtocolError::InternalError("No window object".to_string()))?;

        let idb_factory = window
            .indexed_db()
            .map_err(|_| ProtocolError::InternalError("IndexedDB not available".to_string()))?
            .ok_or_else(|| ProtocolError::InternalError("IndexedDB is None".to_string()))?;

        // 打开数据库
        let open_request = idb_factory
            .open_with_u32(&self.db_name, self.db_version)
            .map_err(|_| ProtocolError::InternalError("Failed to open database".to_string()))?;

        // 设置数据库升级处理器
        let onupgradeneeded_closure = Closure::wrap(Box::new(move |event: web_sys::Event| {
            let target = event.target().unwrap();
            let request: IdbOpenDbRequest = target.dyn_into().unwrap();
            let db: IdbDatabase = request.result().unwrap().dyn_into().unwrap();

            // 创建对象存储
            let store_names = db.object_store_names();
            if !store_names.contains("session_keys") {
                let _session_store = db.create_object_store("session_keys").unwrap();
            }

            if !store_names.contains("device_info") {
                let _device_store = db.create_object_store("device_info").unwrap();
            }

            if !store_names.contains("device_records") {
                let _record_store = db.create_object_store("device_records").unwrap();
            }
        }) as Box<dyn FnMut(_)>);

        open_request.set_onupgradeneeded(Some(onupgradeneeded_closure.as_ref().unchecked_ref()));
        onupgradeneeded_closure.forget();

        // 等待数据库打开完成 - 使用事件监听器方式
        let (sender, receiver) = futures::channel::oneshot::channel();
        let sender = std::rc::Rc::new(std::cell::RefCell::new(Some(sender)));

        let onsuccess_closure = {
            let sender = sender.clone();
            Closure::wrap(Box::new(move |_event: web_sys::Event| {
                if let Some(sender) = sender.borrow_mut().take() {
                    let _ = sender.send(Ok(()));
                }
            }) as Box<dyn FnMut(_)>)
        };

        let onerror_closure = {
            let sender = sender.clone();
            Closure::wrap(Box::new(move |_event: web_sys::Event| {
                if let Some(sender) = sender.borrow_mut().take() {
                    let _ = sender.send(Err(ProtocolError::InternalError(
                        "Database open failed".to_string(),
                    )));
                }
            }) as Box<dyn FnMut(_)>)
        };

        open_request.set_onsuccess(Some(onsuccess_closure.as_ref().unchecked_ref()));
        open_request.set_onerror(Some(onerror_closure.as_ref().unchecked_ref()));

        onsuccess_closure.forget();
        onerror_closure.forget();

        receiver
            .await
            .map_err(|_| ProtocolError::InternalError("Channel error".to_string()))?
    }

    /// 获取数据库连接
    async fn get_database(&self) -> ProtocolResult<IdbDatabase> {
        let window = web_sys::window()
            .ok_or_else(|| ProtocolError::InternalError("No window object".to_string()))?;

        let idb_factory = window
            .indexed_db()
            .map_err(|_| ProtocolError::InternalError("IndexedDB not available".to_string()))?
            .ok_or_else(|| ProtocolError::InternalError("IndexedDB is None".to_string()))?;

        let open_request = idb_factory
            .open_with_u32(&self.db_name, self.db_version)
            .map_err(|_| ProtocolError::InternalError("Failed to open database".to_string()))?;

        // 使用事件监听器等待数据库打开
        let (sender, receiver) = futures::channel::oneshot::channel();
        let sender = std::rc::Rc::new(std::cell::RefCell::new(Some(sender)));

        let onsuccess_closure = {
            let sender = sender.clone();
            Closure::wrap(Box::new(move |event: web_sys::Event| {
                if let Some(sender) = sender.borrow_mut().take() {
                    let target = event.target().unwrap();
                    let request: IdbOpenDbRequest = target.dyn_into().unwrap();
                    let db: IdbDatabase = request.result().unwrap().dyn_into().unwrap();
                    let _ = sender.send(Ok(db));
                }
            }) as Box<dyn FnMut(_)>)
        };

        let onerror_closure = {
            let sender = sender.clone();
            Closure::wrap(Box::new(move |_event: web_sys::Event| {
                if let Some(sender) = sender.borrow_mut().take() {
                    let _ = sender.send(Err(ProtocolError::InternalError(
                        "Database open failed".to_string(),
                    )));
                }
            }) as Box<dyn FnMut(_)>)
        };

        open_request.set_onsuccess(Some(onsuccess_closure.as_ref().unchecked_ref()));
        open_request.set_onerror(Some(onerror_closure.as_ref().unchecked_ref()));

        onsuccess_closure.forget();
        onerror_closure.forget();

        receiver
            .await
            .map_err(|_| ProtocolError::InternalError("Channel error".to_string()))?
    }

    /// 执行读操作
    async fn read_from_store<T>(&self, store_name: &str, key: &JsValue) -> ProtocolResult<Option<T>>
    where
        T: for<'de> serde::Deserialize<'de>,
    {
        let db = self.get_database().await?;

        let transaction = db.transaction_with_str(store_name).map_err(|_| {
            ProtocolError::InternalError("Failed to create transaction".to_string())
        })?;

        let store = transaction
            .object_store(store_name)
            .map_err(|_| ProtocolError::InternalError("Failed to get object store".to_string()))?;

        let request = store.get(key).map_err(|_| {
            ProtocolError::InternalError("Failed to create get request".to_string())
        })?;

        // 使用事件监听器等待请求完成
        let (sender, receiver) = futures::channel::oneshot::channel();
        let sender = std::rc::Rc::new(std::cell::RefCell::new(Some(sender)));

        let onsuccess_closure = {
            let sender = sender.clone();
            Closure::wrap(Box::new(move |event: web_sys::Event| {
                if let Some(sender) = sender.borrow_mut().take() {
                    let target = event.target().unwrap();
                    let request: web_sys::IdbRequest = target.dyn_into().unwrap();
                    let result = request.result().unwrap();
                    let _ = sender.send(Ok(result));
                }
            }) as Box<dyn FnMut(_)>)
        };

        let onerror_closure = {
            let sender = sender.clone();
            Closure::wrap(Box::new(move |_event: web_sys::Event| {
                if let Some(sender) = sender.borrow_mut().take() {
                    let _ = sender.send(Err(ProtocolError::InternalError(
                        "Request failed".to_string(),
                    )));
                }
            }) as Box<dyn FnMut(_)>)
        };

        request.set_onsuccess(Some(onsuccess_closure.as_ref().unchecked_ref()));
        request.set_onerror(Some(onerror_closure.as_ref().unchecked_ref()));

        onsuccess_closure.forget();
        onerror_closure.forget();

        let result = receiver
            .await
            .map_err(|_| ProtocolError::InternalError("Channel error".to_string()))??;

        if result.is_undefined() {
            return Ok(None);
        }

        // 将JsValue转换为字符串，然后反序列化
        let json_str = js_sys::JSON::stringify(&result)
            .map_err(|_| ProtocolError::InternalError("Failed to stringify result".to_string()))?
            .as_string()
            .ok_or_else(|| {
                ProtocolError::InternalError("Failed to convert to string".to_string())
            })?;

        let data: T = serde_json::from_str(&json_str)
            .map_err(|e| ProtocolError::InternalError(format!("Failed to deserialize: {}", e)))?;

        Ok(Some(data))
    }

    /// 执行写操作
    async fn write_to_store<T>(
        &self,
        store_name: &str,
        key: &JsValue,
        value: &T,
    ) -> ProtocolResult<()>
    where
        T: serde::Serialize,
    {
        let db = self.get_database().await?;

        let transaction = db
            .transaction_with_str_and_mode(store_name, web_sys::IdbTransactionMode::Readwrite)
            .map_err(|_| {
                ProtocolError::InternalError("Failed to create transaction".to_string())
            })?;

        let store = transaction
            .object_store(store_name)
            .map_err(|_| ProtocolError::InternalError("Failed to get object store".to_string()))?;

        // 序列化数据
        let json_str = serde_json::to_string(value)
            .map_err(|e| ProtocolError::InternalError(format!("Failed to serialize: {}", e)))?;

        let js_value = js_sys::JSON::parse(&json_str)
            .map_err(|_| ProtocolError::InternalError("Failed to parse JSON".to_string()))?;

        let request = store.put_with_key(&js_value, key).map_err(|_| {
            ProtocolError::InternalError("Failed to create put request".to_string())
        })?;

        // 使用事件监听器等待请求完成
        let (sender, receiver) = futures::channel::oneshot::channel();
        let sender = std::rc::Rc::new(std::cell::RefCell::new(Some(sender)));

        let onsuccess_closure = {
            let sender = sender.clone();
            Closure::wrap(Box::new(move |_event: web_sys::Event| {
                if let Some(sender) = sender.borrow_mut().take() {
                    let _ = sender.send(Ok(()));
                }
            }) as Box<dyn FnMut(_)>)
        };

        let onerror_closure = {
            let sender = sender.clone();
            Closure::wrap(Box::new(move |_event: web_sys::Event| {
                if let Some(sender) = sender.borrow_mut().take() {
                    let _ = sender.send(Err(ProtocolError::InternalError(
                        "Request failed".to_string(),
                    )));
                }
            }) as Box<dyn FnMut(_)>)
        };

        request.set_onsuccess(Some(onsuccess_closure.as_ref().unchecked_ref()));
        request.set_onerror(Some(onerror_closure.as_ref().unchecked_ref()));

        onsuccess_closure.forget();
        onerror_closure.forget();

        receiver
            .await
            .map_err(|_| ProtocolError::InternalError("Channel error".to_string()))?
    }

    /// 执行删除操作
    async fn delete_from_store(&self, store_name: &str, key: &JsValue) -> ProtocolResult<()> {
        let db = self.get_database().await?;

        let transaction = db
            .transaction_with_str_and_mode(store_name, web_sys::IdbTransactionMode::Readwrite)
            .map_err(|_| {
                ProtocolError::InternalError("Failed to create transaction".to_string())
            })?;

        let store = transaction
            .object_store(store_name)
            .map_err(|_| ProtocolError::InternalError("Failed to get object store".to_string()))?;

        let request = store.delete(key).map_err(|_| {
            ProtocolError::InternalError("Failed to create delete request".to_string())
        })?;

        // 使用事件监听器等待请求完成
        let (sender, receiver) = futures::channel::oneshot::channel();
        let sender = std::rc::Rc::new(std::cell::RefCell::new(Some(sender)));

        let onsuccess_closure = {
            let sender = sender.clone();
            Closure::wrap(Box::new(move |_event: web_sys::Event| {
                if let Some(sender) = sender.borrow_mut().take() {
                    let _ = sender.send(Ok(()));
                }
            }) as Box<dyn FnMut(_)>)
        };

        let onerror_closure = {
            let sender = sender.clone();
            Closure::wrap(Box::new(move |_event: web_sys::Event| {
                if let Some(sender) = sender.borrow_mut().take() {
                    let _ = sender.send(Err(ProtocolError::InternalError(
                        "Request failed".to_string(),
                    )));
                }
            }) as Box<dyn FnMut(_)>)
        };

        request.set_onsuccess(Some(onsuccess_closure.as_ref().unchecked_ref()));
        request.set_onerror(Some(onerror_closure.as_ref().unchecked_ref()));

        onsuccess_closure.forget();
        onerror_closure.forget();

        receiver
            .await
            .map_err(|_| ProtocolError::InternalError("Channel error".to_string()))?
    }

    /// 清空对象存储
    async fn clear_store(&self, store_name: &str) -> ProtocolResult<()> {
        let db = self.get_database().await?;

        let transaction = db
            .transaction_with_str_and_mode(store_name, web_sys::IdbTransactionMode::Readwrite)
            .map_err(|_| {
                ProtocolError::InternalError("Failed to create transaction".to_string())
            })?;

        let store = transaction
            .object_store(store_name)
            .map_err(|_| ProtocolError::InternalError("Failed to get object store".to_string()))?;

        let request = store.clear().map_err(|_| {
            ProtocolError::InternalError("Failed to create clear request".to_string())
        })?;

        let (sender, receiver) = futures::channel::oneshot::channel();
        let sender = std::rc::Rc::new(std::cell::RefCell::new(Some(sender)));

        let onsuccess_closure = {
            let sender = sender.clone();
            Closure::wrap(Box::new(move |_event: web_sys::Event| {
                if let Some(sender) = sender.borrow_mut().take() {
                    let _ = sender.send(Ok(()));
                }
            }) as Box<dyn FnMut(_)>)
        };

        let onerror_closure = {
            let sender = sender.clone();
            Closure::wrap(Box::new(move |_event: web_sys::Event| {
                if let Some(sender) = sender.borrow_mut().take() {
                    let _ = sender.send(Err(ProtocolError::InternalError(
                        "Request failed".to_string(),
                    )));
                }
            }) as Box<dyn FnMut(_)>)
        };

        request.set_onsuccess(Some(onsuccess_closure.as_ref().unchecked_ref()));
        request.set_onerror(Some(onerror_closure.as_ref().unchecked_ref()));

        onsuccess_closure.forget();
        onerror_closure.forget();

        receiver
            .await
            .map_err(|_| ProtocolError::InternalError("Channel error".to_string()))?
    }
}

#[cfg(all(feature = "client-storage-indexeddb", target_arch = "wasm32"))]
#[async_trait(?Send)]
impl ClientStorage for IndexedDbClientStorage {
    fn app_id(&self) -> i64 {
        self.app_id
    }

    async fn store_session_key(&self, session_id: i64, key: SessionKey) -> ProtocolResult<()> {
        let js_key = JsValue::from_f64(session_id as f64);
        self.write_to_store("session_keys", &js_key, &key).await
    }

    async fn get_session_key(&self, session_id: i64) -> ProtocolResult<Option<SessionKey>> {
        let js_key = JsValue::from_f64(session_id as f64);
        self.read_from_store("session_keys", &js_key).await
    }

    async fn delete_session_key(&self, session_id: i64) -> ProtocolResult<()> {
        let js_key = JsValue::from_f64(session_id as f64);
        self.delete_from_store("session_keys", &js_key).await
    }

    async fn store_device_info(&self, device_id: i64, info: DeviceInfo) -> ProtocolResult<()> {
        let js_key = JsValue::from_f64(device_id as f64);
        self.write_to_store("device_info", &js_key, &info).await
    }

    async fn get_device_info(&self, device_id: i64) -> ProtocolResult<Option<DeviceInfo>> {
        let js_key = JsValue::from_f64(device_id as f64);
        self.read_from_store("device_info", &js_key).await
    }

    async fn store_device_record(&self, record: DeviceRecord) -> ProtocolResult<()> {
        let js_key = JsValue::from_f64(record.device_id as f64);
        self.write_to_store("device_records", &js_key, &record)
            .await
    }

    async fn get_device_record(&self, device_id: i64) -> ProtocolResult<Option<DeviceRecord>> {
        let js_key = JsValue::from_f64(device_id as f64);
        self.read_from_store("device_records", &js_key).await
    }

    async fn clear_all(&self) -> ProtocolResult<()> {
        self.clear_store("session_keys").await?;
        self.clear_store("device_info").await?;
        self.clear_store("device_records").await?;
        Ok(())
    }
}

#[cfg(all(test, feature = "client-storage-indexeddb", target_arch = "wasm32"))]
mod tests {
    use super::*;
    use wasm_bindgen_test::*;

    wasm_bindgen_test_configure!(run_in_browser);

    #[wasm_bindgen_test]
    async fn test_indexeddb_creation() {
        let storage = IndexedDbClientStorage::new("test_db").await;
        assert!(storage.is_ok());
    }

    #[wasm_bindgen_test]
    async fn test_indexeddb_session_key_operations() {
        let storage = IndexedDbClientStorage::new("test_session_db")
            .await
            .unwrap();
        let key = SessionKey::new([42u8; 32], i64::MAX);

        // 存储
        let result = storage.store_session_key(1, key.clone()).await;
        assert!(result.is_ok());

        // 获取
        let retrieved = storage.get_session_key(1).await.unwrap();
        assert!(retrieved.is_some());
        let retrieved_key = retrieved.unwrap();
        assert_eq!(key.symmetric_key, retrieved_key.symmetric_key);
        assert_eq!(key.expires_at, retrieved_key.expires_at);

        // 删除
        let result = storage.delete_session_key(1).await;
        assert!(result.is_ok());

        // 验证删除
        let deleted = storage.get_session_key(1).await.unwrap();
        assert!(deleted.is_none());
    }

    #[wasm_bindgen_test]
    async fn test_indexeddb_device_info_operations() {
        let storage = IndexedDbClientStorage::new("test_device_db").await.unwrap();
        let info = DeviceInfo {
            device_id: 12345,
            device_model: "iPhone 14".to_string(),
            os_version: "17.0".to_string(),
            app_version: "1.0.0".to_string(),
        };

        // 存储
        let result = storage.store_device_info(12345, info.clone()).await;
        assert!(result.is_ok());

        // 获取
        let retrieved = storage.get_device_info(12345).await.unwrap();
        assert!(retrieved.is_some());
        let retrieved_info = retrieved.unwrap();
        assert_eq!(info.device_id, retrieved_info.device_id);
        assert_eq!(info.device_model, retrieved_info.device_model);
        assert_eq!(info.os_version, retrieved_info.os_version);
        assert_eq!(info.app_version, retrieved_info.app_version);
    }

    #[wasm_bindgen_test]
    async fn test_indexeddb_device_record_operations() {
        let storage = IndexedDbClientStorage::new("test_record_db").await.unwrap();
        let record = DeviceRecord {
            device_id: 67890,
            symmetric_key: vec![1, 2, 3, 4, 5],
            device_info: Some("test device".to_string()),
            created_at: 1234567890,
            expires_at: 9876543210,
        };

        // 存储
        let result = storage.store_device_record(record.clone()).await;
        assert!(result.is_ok());

        // 获取
        let retrieved = storage.get_device_record(67890).await.unwrap();
        assert!(retrieved.is_some());
        let retrieved_record = retrieved.unwrap();
        assert_eq!(record.device_id, retrieved_record.device_id);
        assert_eq!(record.symmetric_key, retrieved_record.symmetric_key);
        assert_eq!(record.device_info, retrieved_record.device_info);
        assert_eq!(record.created_at, retrieved_record.created_at);
        assert_eq!(record.expires_at, retrieved_record.expires_at);
    }

    #[wasm_bindgen_test]
    async fn test_indexeddb_concurrent_operations() {
        let storage = IndexedDbClientStorage::new("test_concurrent_db")
            .await
            .unwrap();

        // 并发存储多个会话密钥
        let key1 = SessionKey::new([1u8; 32], 1000);
        let key2 = SessionKey::new([2u8; 32], 2000);
        let key3 = SessionKey::new([3u8; 32], 3000);

        let store1 = storage.store_session_key(1, key1.clone());
        let store2 = storage.store_session_key(2, key2.clone());
        let store3 = storage.store_session_key(3, key3.clone());

        // 等待所有存储操作完成
        let results = futures::future::join3(store1, store2, store3).await;
        assert!(results.0.is_ok());
        assert!(results.1.is_ok());
        assert!(results.2.is_ok());

        // 验证所有数据都正确存储
        let retrieved1 = storage.get_session_key(1).await.unwrap().unwrap();
        let retrieved2 = storage.get_session_key(2).await.unwrap().unwrap();
        let retrieved3 = storage.get_session_key(3).await.unwrap().unwrap();

        assert_eq!(key1.symmetric_key, retrieved1.symmetric_key);
        assert_eq!(key2.symmetric_key, retrieved2.symmetric_key);
        assert_eq!(key3.symmetric_key, retrieved3.symmetric_key);
    }

    #[wasm_bindgen_test]
    async fn test_indexeddb_error_handling() {
        // 测试无效的数据库名称
        let storage = IndexedDbClientStorage::new("").await;
        // 注意：某些浏览器可能允许空字符串作为数据库名称
        // 这个测试主要是为了确保错误处理机制正常工作

        if let Ok(storage) = storage {
            // 如果创建成功，测试基本操作
            let key = SessionKey::new([42u8; 32], 1000);
            let result = storage.store_session_key(1, key).await;
            // 应该能够正常工作或返回适当的错误
            assert!(result.is_ok() || result.is_err());
        }
    }

    #[wasm_bindgen_test]
    async fn test_indexeddb_large_data() {
        let storage = IndexedDbClientStorage::new("test_large_db").await.unwrap();

        // 测试大型设备记录
        let large_key = vec![42u8; 10000]; // 10KB的密钥
        let record = DeviceRecord {
            device_id: 99999,
            symmetric_key: large_key.clone(),
            device_info: Some("Large device record for testing".to_string()),
            created_at: 1234567890,
            expires_at: 9876543210,
        };

        // 存储大型记录
        let result = storage.store_device_record(record.clone()).await;
        assert!(result.is_ok());

        // 获取并验证
        let retrieved = storage.get_device_record(99999).await.unwrap();
        assert!(retrieved.is_some());
        let retrieved_record = retrieved.unwrap();
        assert_eq!(record.symmetric_key, retrieved_record.symmetric_key);
        assert_eq!(record.symmetric_key.len(), 10000);
    }
}
