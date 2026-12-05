//! 存储模块
//!
//! 提供文件存储的抽象层，支持本地存储、代理S3和直接S3三种模式。

mod cdn;
pub use cdn::{CdnSignError, CdnSigner};
pub mod error;
pub mod local;
mod object_key;
pub use object_key::ObjectKey;
#[cfg(feature = "miniapp-distribution")]
pub(crate) mod package_integrity;
mod signing;
pub mod traits;
mod transfer;
#[doc(hidden)]
pub use signing::TransferSigner;
pub(crate) use signing::TRANSFER_PATH;
pub use transfer::FileStorage;
pub mod types;
pub mod utils;

#[cfg(feature = "s3-storage")]
pub mod direct_s3;
#[cfg(feature = "s3-storage")]
pub mod proxy_s3;

// 重新导出主要类型
pub use error::StorageError;
pub use local::LocalStorageBackend;
pub use traits::StorageBackend;
pub use types::*;

#[cfg(feature = "s3-storage")]
pub use direct_s3::DirectS3StorageBackend;
#[cfg(feature = "s3-storage")]
pub use proxy_s3::ProxyS3StorageBackend;

use crate::config::{FileSystemConfig, StorageModeConfig};
use std::sync::Arc;

/// Reserved platform exports bucket, outside the legacy file service's bucket list.
pub const PLATFORM_EXPORTS_BUCKET: &str = "mp-exports";

/// 根据配置创建存储后端
pub fn create_storage_backend(config: &FileSystemConfig) -> Arc<dyn StorageBackend> {
    create_storage_backend_with_signer(config, None)
}

/// Builds the same backend with an application signer when its transport uses mp-server.
fn create_storage_backend_with_signer(
    config: &FileSystemConfig,
    signer: Option<Arc<TransferSigner>>,
) -> Arc<dyn StorageBackend> {
    match config.storage_mode {
        StorageModeConfig::Local => {
            log::warn!("✅ S3 storage is not enabled, local storage");
            Arc::new(LocalStorageBackend::new(config.local.clone()).with_transfer_signer(signer))
        }
        #[cfg(feature = "s3-storage")]
        StorageModeConfig::ProxyS3 => {
            log::warn!("✅ S3 storage is enabled, ProxyS3 storage");
            Arc::new(ProxyS3StorageBackend::new(config.s3.clone()).with_transfer_signer(signer))
        }
        #[cfg(feature = "s3-storage")]
        StorageModeConfig::DirectS3 => {
            log::warn!("✅ S3 storage is enabled, DirectS3 storage");
            Arc::new(DirectS3StorageBackend::new(config.s3.clone()))
        }
        #[cfg(not(feature = "s3-storage"))]
        StorageModeConfig::ProxyS3 | StorageModeConfig::DirectS3 => {
            log::warn!("⚠️ S3 storage is not enabled, falling back to local storage");
            Arc::new(LocalStorageBackend::new(config.local.clone()).with_transfer_signer(signer))
        }
    }
}
