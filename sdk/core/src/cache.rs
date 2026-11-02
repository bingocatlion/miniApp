//! 文件本地缓存模块
//!
//! 提供解密后文件的本地缓存功能，仅在原生平台可用

#[cfg(not(target_arch = "wasm32"))]
use std::collections::HashMap;
#[cfg(not(target_arch = "wasm32"))]
use std::fs;
#[cfg(not(target_arch = "wasm32"))]
use std::path::{Path, PathBuf};

#[cfg(not(target_arch = "wasm32"))]
use crate::errors::{Result, SdkError};
#[cfg(not(target_arch = "wasm32"))]
use crate::file_models::CachedFileInfo;

/// 默认缓存最大大小 (100MB)
#[cfg(not(target_arch = "wasm32"))]
pub const DEFAULT_MAX_CACHE_SIZE: u64 = 100 * 1024 * 1024;

/// 默认缓存过期时间 (7天)
#[cfg(not(target_arch = "wasm32"))]
pub const DEFAULT_CACHE_TTL_SECS: i64 = 7 * 24 * 60 * 60;

/// 缓存配置
#[cfg(not(target_arch = "wasm32"))]
#[derive(Debug, Clone)]
pub struct CacheConfig {
    /// 缓存目录
    pub cache_dir: PathBuf,
    /// 最大缓存大小（字节）
    pub max_size: u64,
    /// 缓存过期时间（秒）
    pub ttl_secs: i64,
}

#[cfg(not(target_arch = "wasm32"))]
impl Default for CacheConfig {
    fn default() -> Self {
        Self {
            cache_dir: std::env::temp_dir().join("mp_cache").join("app_0"),
            max_size: DEFAULT_MAX_CACHE_SIZE,
            ttl_secs: DEFAULT_CACHE_TTL_SECS,
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl CacheConfig {
    /// 将缓存目录绑定到 app_id 命名空间，避免多 app_id 实例串缓存。
    pub fn with_app_id(mut self, app_id: i64) -> Self {
        let scope = format!("app_{}", app_id.max(0));
        if !self.cache_dir.ends_with(&scope) {
            self.cache_dir = self.cache_dir.join(scope);
        }
        self
    }
}

/// 文件缓存管理器
#[cfg(not(target_arch = "wasm32"))]
pub struct FileCache {
    config: CacheConfig,
    /// 缓存索引 (file_id -> CachedFileInfo)
    index: HashMap<String, CachedFileInfo>,
    /// 当前缓存大小
    current_size: u64,
}

#[cfg(not(target_arch = "wasm32"))]
impl FileCache {
    /// 创建新的缓存管理器
    pub fn new(config: CacheConfig) -> Result<Self> {
        // 确保缓存目录存在
        fs::create_dir_all(&config.cache_dir)
            .map_err(|e| SdkError::Io(format!("创建缓存目录失败: {}", e)))?;

        let mut cache = Self {
            config,
            index: HashMap::new(),
            current_size: 0,
        };

        // 加载现有缓存索引
        cache.load_index()?;

        Ok(cache)
    }

    /// 使用默认配置创建
    pub fn with_defaults() -> Result<Self> {
        Self::new(CacheConfig::default())
    }

    /// 使用带 app_id 命名空间的默认配置创建。
    pub fn with_defaults_for_app(app_id: i64) -> Result<Self> {
        Self::new(CacheConfig::default().with_app_id(app_id))
    }

    /// 获取缓存目录
    pub fn cache_dir(&self) -> &Path {
        &self.config.cache_dir
    }

    /// 获取当前缓存大小
    pub fn current_size(&self) -> u64 {
        self.current_size
    }

    /// 获取缓存文件数量
    pub fn file_count(&self) -> usize {
        self.index.len()
    }

    /// 检查文件是否已缓存
    pub fn contains(&self, file_id: &str) -> bool {
        self.index.contains_key(file_id)
    }

    /// 获取缓存文件信息
    pub fn get_info(&self, file_id: &str) -> Option<&CachedFileInfo> {
        self.index.get(file_id)
    }

    /// 获取缓存文件路径
    pub fn get_path(&self, file_id: &str) -> Option<PathBuf> {
        self.index
            .get(file_id)
            .map(|info| PathBuf::from(&info.local_path))
    }

    /// 读取缓存文件
    pub fn read(&mut self, file_id: &str) -> Result<Option<Vec<u8>>> {
        if let Some(info) = self.index.get_mut(file_id) {
            // 检查是否过期
            let now = crate::time::utc_now();
            let cache_age = (now - info.cached_at).num_seconds();

            if cache_age > self.config.ttl_secs {
                // 缓存过期，删除
                self.remove(file_id)?;
                return Ok(None);
            }

            // 更新最后访问时间
            info.last_accessed_at = now;

            // 读取文件
            let data = fs::read(&info.local_path)
                .map_err(|e| SdkError::Io(format!("读取缓存文件失败: {}", e)))?;

            Ok(Some(data))
        } else {
            Ok(None)
        }
    }

    /// 写入缓存
    pub fn write(&mut self, file_id: &str, data: &[u8], is_decrypted: bool) -> Result<PathBuf> {
        let file_size = data.len() as u64;

        // 检查是否需要清理空间
        while self.current_size + file_size > self.config.max_size && !self.index.is_empty() {
            self.evict_lru()?;
        }

        // 生成本地路径
        let local_path = self.generate_path(file_id);

        // 确保父目录存在
        if let Some(parent) = local_path.parent() {
            fs::create_dir_all(parent)
                .map_err(|e| SdkError::Io(format!("创建缓存子目录失败: {}", e)))?;
        }

        // 写入文件
        fs::write(&local_path, data)
            .map_err(|e| SdkError::Io(format!("写入缓存文件失败: {}", e)))?;

        // 更新索引
        let now = crate::time::utc_now();
        let info = CachedFileInfo {
            file_id: file_id.to_string(),
            local_path: local_path.to_string_lossy().to_string(),
            is_decrypted,
            cached_at: now,
            last_accessed_at: now,
            file_size: file_size as i64,
        };

        // 如果已存在，先减去旧大小
        if let Some(old_info) = self.index.get(file_id) {
            self.current_size -= old_info.file_size as u64;
        }

        self.index.insert(file_id.to_string(), info);
        self.current_size += file_size;

        // 保存索引
        self.save_index()?;

        Ok(local_path)
    }

    /// 删除缓存文件
    pub fn remove(&mut self, file_id: &str) -> Result<bool> {
        if let Some(info) = self.index.remove(file_id) {
            // 删除文件
            if Path::new(&info.local_path).exists() {
                fs::remove_file(&info.local_path)
                    .map_err(|e| SdkError::Io(format!("删除缓存文件失败: {}", e)))?;
            }

            self.current_size -= info.file_size as u64;
            self.save_index()?;

            Ok(true)
        } else {
            Ok(false)
        }
    }

    /// 清空所有缓存
    pub fn clear(&mut self) -> Result<()> {
        for info in self.index.values() {
            if Path::new(&info.local_path).exists() {
                let _ = fs::remove_file(&info.local_path);
            }
        }

        self.index.clear();
        self.current_size = 0;
        self.save_index()?;

        Ok(())
    }

    /// 清理过期缓存
    pub fn cleanup_expired(&mut self) -> Result<usize> {
        let now = crate::time::utc_now();
        let expired: Vec<String> = self
            .index
            .iter()
            .filter(|(_, info)| (now - info.cached_at).num_seconds() > self.config.ttl_secs)
            .map(|(id, _)| id.clone())
            .collect();

        let count = expired.len();
        for file_id in expired {
            self.remove(&file_id)?;
        }

        Ok(count)
    }

    /// 获取缓存统计
    pub fn stats(&self) -> CacheStats {
        CacheStats {
            file_count: self.index.len(),
            total_size: self.current_size,
            max_size: self.config.max_size,
            usage_percent: if self.config.max_size > 0 {
                (self.current_size as f64 / self.config.max_size as f64 * 100.0) as u8
            } else {
                0
            },
        }
    }

    // ========================================================================
    // 私有方法
    // ========================================================================

    /// 生成本地文件路径
    fn generate_path(&self, file_id: &str) -> PathBuf {
        // 使用 file_id 的前两个字符作为子目录
        let prefix = if file_id.len() >= 2 {
            &file_id[..2]
        } else {
            "00"
        };

        self.config.cache_dir.join(prefix).join(file_id)
    }

    /// 加载缓存索引
    fn load_index(&mut self) -> Result<()> {
        let index_path = self.config.cache_dir.join("index.json");

        if index_path.exists() {
            let content = fs::read_to_string(&index_path)
                .map_err(|e| SdkError::Io(format!("读取索引失败: {}", e)))?;

            let entries: Vec<CachedFileInfo> = serde_json::from_str(&content).unwrap_or_default();

            for info in entries {
                // 验证文件是否存在
                if Path::new(&info.local_path).exists() {
                    self.current_size += info.file_size as u64;
                    self.index.insert(info.file_id.clone(), info);
                }
            }
        }

        Ok(())
    }

    /// 保存缓存索引
    fn save_index(&self) -> Result<()> {
        let index_path = self.config.cache_dir.join("index.json");
        let entries: Vec<&CachedFileInfo> = self.index.values().collect();

        let content = serde_json::to_string_pretty(&entries)
            .map_err(|e| SdkError::Parse(format!("序列化索引失败: {}", e)))?;

        fs::write(&index_path, content)
            .map_err(|e| SdkError::Io(format!("保存索引失败: {}", e)))?;

        Ok(())
    }

    /// LRU 淘汰
    fn evict_lru(&mut self) -> Result<()> {
        // 找到最久未访问的文件
        let lru_id = self
            .index
            .iter()
            .min_by_key(|(_, info)| info.last_accessed_at)
            .map(|(id, _)| id.clone());

        if let Some(file_id) = lru_id {
            self.remove(&file_id)?;
        }

        Ok(())
    }
}

/// 缓存统计
#[cfg(not(target_arch = "wasm32"))]
#[derive(Debug, Clone)]
pub struct CacheStats {
    /// 缓存文件数量
    pub file_count: usize,
    /// 当前缓存大小（字节）
    pub total_size: u64,
    /// 最大缓存大小（字节）
    pub max_size: u64,
    /// 使用率（百分比）
    pub usage_percent: u8,
}

#[cfg(test)]
#[cfg(not(target_arch = "wasm32"))]
mod tests {
    use super::*;
    use std::env::temp_dir;

    fn test_config() -> CacheConfig {
        CacheConfig {
            cache_dir: temp_dir().join(format!("mp_cache_test_{}", rand::random::<u32>())),
            max_size: 1024 * 1024, // 1MB
            ttl_secs: 3600,
        }
    }

    #[test]
    fn test_cache_write_read() {
        let config = test_config();
        let mut cache = FileCache::new(config.clone()).unwrap();

        let file_id = "test_file_1";
        let data = b"Hello, World!";

        // 写入
        let path = cache.write(file_id, data, true).unwrap();
        assert!(path.exists());
        assert!(cache.contains(file_id));

        // 读取
        let read_data = cache.read(file_id).unwrap().unwrap();
        assert_eq!(read_data, data);

        // 清理
        cache.clear().unwrap();
        fs::remove_dir_all(&config.cache_dir).ok();
    }

    #[test]
    fn test_cache_remove() {
        let config = test_config();
        let mut cache = FileCache::new(config.clone()).unwrap();

        let file_id = "test_file_2";
        let data = b"Test data";

        cache.write(file_id, data, true).unwrap();
        assert!(cache.contains(file_id));

        cache.remove(file_id).unwrap();
        assert!(!cache.contains(file_id));

        // 清理
        cache.clear().unwrap();
        fs::remove_dir_all(&config.cache_dir).ok();
    }

    #[test]
    fn test_cache_lru_eviction() {
        let config = CacheConfig {
            cache_dir: temp_dir().join(format!("mp_cache_test_{}", rand::random::<u32>())),
            max_size: 100, // 很小的缓存
            ttl_secs: 3600,
        };

        let mut cache = FileCache::new(config.clone()).unwrap();

        // 写入多个文件，触发LRU淘汰
        cache.write("file_1", &[0u8; 40], true).unwrap();
        cache.write("file_2", &[0u8; 40], true).unwrap();
        cache.write("file_3", &[0u8; 40], true).unwrap();

        // 由于空间限制，最早的文件应该被淘汰
        assert!(cache.file_count() <= 2);

        // 清理
        cache.clear().unwrap();
        fs::remove_dir_all(&config.cache_dir).ok();
    }

    #[test]
    fn test_cache_stats() {
        let config = test_config();
        let mut cache = FileCache::new(config.clone()).unwrap();

        let data = b"Test data for stats";
        cache.write("stats_test", data, true).unwrap();

        let stats = cache.stats();
        assert_eq!(stats.file_count, 1);
        assert_eq!(stats.total_size, data.len() as u64);

        // 清理
        cache.clear().unwrap();
        fs::remove_dir_all(&config.cache_dir).ok();
    }
}
