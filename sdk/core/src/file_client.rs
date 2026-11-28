//! 文件上传下载客户端
//!
//! 提供文件上传、下载、分片上传等功能

use crate::api_client::SimpleHttpClient;
#[cfg(not(target_arch = "wasm32"))]
use crate::api_client::{HttpClient, HttpMethod, HttpRequest, HttpResponse};
use crate::errors::{Result, SdkError};
use crate::file_models::*;
#[cfg(not(target_arch = "wasm32"))]
use base64::{engine::general_purpose::STANDARD as BASE64, Engine as _};

#[cfg(not(target_arch = "wasm32"))]
use crate::crypto::deserialize_encrypted_with_len;
#[cfg(not(target_arch = "wasm32"))]
use crate::crypto::{calculate_md5, deserialize_encrypted, serialize_encrypted, FileEncryptor};

/// 分片大小 (5MB)
pub const DEFAULT_CHUNK_SIZE: usize = 5 * 1024 * 1024;

/// 文件客户端
#[derive(Clone)]
pub struct FileClient {
    http_client: SimpleHttpClient,
    base_url: String,
    auth_token: Option<String>,
    app_id: i64,
}

#[cfg(not(target_arch = "wasm32"))]
impl FileClient {
    /// 创建新的文件客户端
    pub fn new(base_url: String) -> Self {
        Self {
            http_client: SimpleHttpClient::new(),
            base_url,
            auth_token: None,
            app_id: 0,
        }
    }

    /// 创建带认证的文件客户端
    pub fn with_auth(base_url: String, token: String) -> Self {
        Self {
            http_client: SimpleHttpClient::new(),
            base_url,
            auth_token: Some(token),
            app_id: 0,
        }
    }

    /// 设置认证 token
    pub fn set_auth_token(&mut self, token: String) {
        self.auth_token = Some(token);
    }

    /// 清除认证 token
    pub fn clear_auth_token(&mut self) {
        self.auth_token = None;
    }

    /// 设置 app_id（用于透传到 HTTP 请求头）
    pub fn set_app_id(&mut self, app_id: i64) {
        self.app_id = app_id.max(0);
    }

    /// 获取当前 app_id
    pub fn app_id(&self) -> i64 {
        self.app_id
    }

    /// 获取 Base URL
    pub fn get_base_url(&self) -> &str {
        &self.base_url
    }

    /// 获取认证 token
    pub fn get_auth_token(&self) -> Option<String> {
        self.auth_token.clone()
    }

    /// 获取认证 headers
    fn auth_headers(&self) -> Vec<(&str, String)> {
        let mut headers = vec![("X-App-Id", self.app_id.max(0).to_string())];
        if let Some(token) = &self.auth_token {
            headers.push(("Authorization", format!("Bearer {}", token)));
        }
        headers
    }

    /// 获取文件系统配置
    ///
    /// 在上传文件之前调用，获取服务器支持的存储模式、文件大小限制、允许的MIME类型等
    pub async fn get_fs_config(&self) -> Result<FsConfigResponse> {
        self.get_file_json(format!("{}/api/v1/files/fs-config", self.base_url))
            .await
    }

    /// 获取带认证的文件响应，保留原始状态和响应头。
    async fn get_authenticated(&self, url: String) -> Result<HttpResponse> {
        let mut request = HttpRequest::new(HttpMethod::GET, url);
        request.headers = self
            .auth_headers()
            .into_iter()
            .map(|(name, value)| (name.to_owned(), value))
            .collect();
        self.http_client.request(request).await
    }

    /// 读取文件 API 的标准信封，保留 HTTP 和业务错误。
    async fn get_file_json<T: for<'de> serde::Deserialize<'de>>(&self, url: String) -> Result<T> {
        let response = self.get_authenticated(url).await?;
        if !response.is_success() {
            return Err(SdkError::Api {
                code: i32::from(response.status),
                message: String::from_utf8(response.body).unwrap_or_default(),
            });
        }
        let body = String::from_utf8(response.body)
            .map_err(|e| SdkError::Parse(format!("响应编码错误: {}", e)))?;
        let result: ApiResponse<T> = serde_json::from_str(&body)
            .map_err(|e| SdkError::Parse(format!("解析响应失败: {}", e)))?;

        if result.code == 0 {
            result.data.ok_or_else(|| SdkError::Api {
                code: -1,
                message: "响应数据为空".to_string(),
            })
        } else {
            Err(SdkError::Api {
                code: result.code,
                message: result.message,
            })
        }
    }

    /// 检查 MD5 是否已存在（秒传检查）
    pub async fn check_md5(&self, bucket: &str, md5: &str) -> Result<CheckMd5Response> {
        let url = format!("{}/api/v1/files/check-md5", self.base_url);
        let request = CheckMd5Request {
            bucket: bucket.to_string(),
            md5: md5.to_string(),
        };

        // 构建认证 headers
        let auth_headers = self.auth_headers();
        let headers: Vec<(&str, &str)> =
            auth_headers.iter().map(|(k, v)| (*k, v.as_str())).collect();

        let response = self
            .http_client
            .post_json_with_headers(&url, &request, &headers)
            .await?;
        let body = String::from_utf8(response.body)
            .map_err(|e| SdkError::Parse(format!("响应编码错误: {}", e)))?;
        let result: ApiResponse<CheckMd5Response> = serde_json::from_str(&body)
            .map_err(|e| SdkError::Parse(format!("解析响应失败: {}", e)))?;

        if result.code == 0 {
            result.data.ok_or_else(|| SdkError::Api {
                code: -1,
                message: "响应数据为空".to_string(),
            })
        } else {
            Err(SdkError::Api {
                code: result.code,
                message: result.message,
            })
        }
    }

    /// 上传文件
    ///
    /// 秒传逻辑：
    /// 1. 计算原文件MD5，检查服务器是否已存在
    /// 2. 如果存在且服务器返回了encryption_key，与本地密钥比较
    ///    - 密钥相同：秒传成功
    ///    - 密钥不同/本地无密钥：重新加密上传
    /// 3. 如果不存在，正常上传并发送密钥给服务器保存
    pub async fn upload(
        &self,
        data: &[u8],
        filename: &str,
        bucket: &str,
        encrypt_type: EncryptType,
        encryption_key: Option<&[u8]>,
    ) -> Result<UploadResponse> {
        // 计算原始数据的MD5（用于秒传检测，不是加密后的数据）
        let original_md5 = calculate_md5(data);

        // 将密钥转为Base64用于传输和比较
        let key_base64 = encryption_key.map(|k| BASE64.encode(k));

        // 先检查是否已存在（秒传）
        if let Ok(check_result) = self.check_md5(bucket, &original_md5).await {
            if check_result.exists {
                if let Some(file_id) = check_result.file_id {
                    // 检查服务器返回的密钥是否与本地密钥一致
                    let can_instant_upload = match (&check_result.encryption_key, &key_base64) {
                        // 服务器有密钥，本地也有密钥，且相同
                        (Some(server_key), Some(local_key)) if server_key == local_key => true,
                        // 服务器无密钥，本地也无密钥（非加密文件）
                        (None, None) => true,
                        // 其他情况（密钥不匹配或一方有一方没有）不能秒传
                        _ => false,
                    };

                    if can_instant_upload {
                        // 秒传成功，返回已存在的文件ID
                        return Ok(UploadResponse {
                            file_id,
                            storage_path: String::new(),
                            file_size: data.len() as i64,
                            md5: original_md5,
                        });
                    }
                    // 密钥不匹配，继续执行上传流程
                }
            }
        }

        // 根据加密类型处理数据
        let upload_data = if encrypt_type.requires_encryption() {
            if let Some(key) = encryption_key {
                let encryptor = FileEncryptor::new(encrypt_type, key)?;
                let encrypted = encryptor.encrypt(data)?;
                serialize_encrypted(&encrypted)
            } else {
                return Err(SdkError::Validation("加密类型需要提供密钥".to_string()));
            }
        } else {
            data.to_vec()
        };

        // 构建multipart表单上传
        let url = format!("{}/api/v1/files/upload", self.base_url);

        // 构建认证 headers
        let auth_headers = self.auth_headers();
        let headers: Vec<(&str, &str)> =
            auth_headers.iter().map(|(k, v)| (*k, v.as_str())).collect();

        // 构建表单字段，包含密钥
        let mut fields = vec![
            ("bucket", bucket.to_string()),
            ("md5", original_md5.clone()),
            ("encrypt_type", encrypt_type.as_u8().to_string()),
        ];
        if let Some(ref key_b64) = key_base64 {
            fields.push(("encryption_key", key_b64.clone()));
        }
        let fields_ref: Vec<(&str, &str)> = fields.iter().map(|(k, v)| (*k, v.as_str())).collect();

        // 使用原始数据的MD5（服务器不验证，仅作为文件标识）
        let response = self
            .http_client
            .upload_multipart_with_headers(&url, &upload_data, filename, &fields_ref, &headers)
            .await?;

        let body = String::from_utf8(response.body)
            .map_err(|e| SdkError::Parse(format!("响应编码错误: {}", e)))?;
        let result: ApiResponse<UploadResponse> = serde_json::from_str(&body)
            .map_err(|e| SdkError::Parse(format!("解析响应失败: {}", e)))?;

        if result.code == 0 {
            result.data.ok_or_else(|| SdkError::Api {
                code: -1,
                message: "响应数据为空".to_string(),
            })
        } else {
            Err(SdkError::Api {
                code: result.code,
                message: result.message,
            })
        }
    }

    /// 下载文件
    pub async fn download(
        &self,
        file_id: &str,
        encryption_key: Option<&[u8]>,
    ) -> Result<DownloadResult> {
        self.download_from_bucket(file_id, "public", encryption_key)
            .await
    }

    /// 从指定 bucket 下载文件
    pub async fn download_from_bucket(
        &self,
        file_id: &str,
        bucket: &str,
        encryption_key: Option<&[u8]>,
    ) -> Result<DownloadResult> {
        let url = format!(
            "{}/api/v1/file-download/{}?bucket={}",
            self.base_url, file_id, bucket
        );

        // 构建认证 headers
        let auth_headers = self.auth_headers();
        let headers: Vec<(&str, &str)> =
            auth_headers.iter().map(|(k, v)| (*k, v.as_str())).collect();

        let data = self
            .http_client
            .get_bytes_with_headers(&url, &headers)
            .await?;

        // 解析文件ID获取加密类型
        let parsed = ParsedFileId::parse(file_id);

        let plaintext = if let Some(parsed) = &parsed {
            if parsed.encrypt_type.requires_encryption() {
                if let Some(key) = encryption_key {
                    let encryptor = FileEncryptor::new(parsed.encrypt_type, key)?;

                    // Support multiple concatenated encrypted blocks (multipart upload)
                    let mut decrypted_data = Vec::new();
                    let mut offset = 0;
                    while offset < data.len() {
                        let (encrypted, consumed) =
                            deserialize_encrypted_with_len(&data[offset..])?;
                        let decrypted = encryptor.decrypt(&encrypted)?;
                        decrypted_data.extend_from_slice(&decrypted.plaintext);
                        offset += consumed;
                    }
                    decrypted_data
                } else {
                    return Err(SdkError::Validation(
                        "文件已加密，需要提供解密密钥".to_string(),
                    ));
                }
            } else {
                data
            }
        } else {
            data
        };

        Ok(DownloadResult {
            data: plaintext,
            content_type: None,
            is_partial: false,
            range: None,
        })
    }

    /// Range 下载
    pub async fn download_range(
        &self,
        file_id: &str,
        start: i64,
        end: i64,
    ) -> Result<DownloadResult> {
        self.download_range_from_bucket(file_id, "public", start, end)
            .await
    }

    /// 下载原始 Range 数据（不解密）
    pub async fn download_raw_range(
        &self,
        file_id: &str,
        bucket: &str,
        start: i64,
        end: i64,
    ) -> Result<Vec<u8>> {
        Ok(self
            .download_range_from_bucket(file_id, bucket, start, end)
            .await?
            .data)
    }

    /// 从指定 bucket 进行 Range 下载
    pub async fn download_range_from_bucket(
        &self,
        file_id: &str,
        bucket: &str,
        start: i64,
        end: i64,
    ) -> Result<DownloadResult> {
        if start < 0 || end < start {
            return Err(SdkError::Validation("无效的文件字节范围".into()));
        }
        let url = format!(
            "{}/api/v1/file-download/{}?bucket={}&start={}&end={}",
            self.base_url, file_id, bucket, start, end
        );

        let response = self.get_authenticated(url).await?;
        if response.status != 206 {
            return Err(SdkError::network(format!(
                "范围下载失败: HTTP {}",
                response.status
            )));
        }
        let range = verified_range(&response, start, end)
            .ok_or_else(|| SdkError::Parse("文件字节范围与响应不符".into()))?;
        Ok(DownloadResult {
            data: response.body,
            content_type: None,
            is_partial: true,
            range: Some(range),
        })
    }

    /// 获取文件信息
    pub async fn get_file_info(&self, file_id: &str) -> Result<FileInfo> {
        self.get_file_json(format!("{}/api/v1/files/{file_id}/info", self.base_url))
            .await
    }

    /// 删除文件
    pub async fn delete(&self, file_id: &str) -> Result<()> {
        let url = format!("{}/api/v1/files/{}", self.base_url, file_id);

        // Build auth headers
        let auth_headers = self.auth_headers();

        // Use HttpRequest manually since delete() shortcut doesn't support headers
        let mut request = HttpRequest::new(HttpMethod::DELETE, url);
        for (k, v) in auth_headers {
            request = request.with_header(k.to_string(), v);
        }

        let response = self.http_client.request(request).await?;

        let body = String::from_utf8(response.body)
            .map_err(|e| SdkError::Parse(format!("响应编码错误: {}", e)))?;
        let result: ApiResponse<()> = serde_json::from_str(&body)
            .map_err(|e| SdkError::Parse(format!("解析响应失败: {}", e)))?;

        if result.code == 0 {
            Ok(())
        } else {
            Err(SdkError::Api {
                code: result.code,
                message: result.message,
            })
        }
    }

    // ========================================================================
    // DirectS3 模式 - 预签名 URL 相关方法
    // ========================================================================

    /// 获取预签名上传 URL（DirectS3 模式）
    ///
    /// 用于 DirectS3 模式下，客户端获取预签名 URL 后直接上传到 S3
    ///
    /// # 流程
    /// 1. 客户端调用此方法获取预签名 URL 和 file_id
    /// 2. 客户端使用返回的 URL 直接上传文件到 S3（使用 PUT 方法）
    /// 3. 上传完成后调用 `confirm_direct_upload` 确认上传
    pub async fn get_presigned_upload_url(
        &self,
        request: &PresignedUploadRequest,
    ) -> Result<PresignedUploadResponse> {
        let url = format!("{}/api/v1/files/presigned/upload", self.base_url);

        let auth_headers = self.auth_headers();
        let headers: Vec<(&str, &str)> =
            auth_headers.iter().map(|(k, v)| (*k, v.as_str())).collect();

        let response = self
            .http_client
            .post_json_with_headers(&url, &request, &headers)
            .await?;
        let body = String::from_utf8(response.body)
            .map_err(|e| SdkError::Parse(format!("响应编码错误: {}", e)))?;
        let result: ApiResponse<PresignedUploadResponse> = serde_json::from_str(&body)
            .map_err(|e| SdkError::Parse(format!("解析响应失败: {}", e)))?;

        if result.code == 0 {
            result.data.ok_or_else(|| SdkError::Api {
                code: -1,
                message: "响应数据为空".to_string(),
            })
        } else {
            Err(SdkError::Api {
                code: result.code,
                message: result.message,
            })
        }
    }

    /// 获取预签名下载 URL（DirectS3 模式）
    ///
    /// 用于 DirectS3 模式下，客户端获取下载 URL
    /// - 对于公开桶：返回直接访问 URL（direct_url = true）
    /// - 对于私有桶：返回预签名 URL
    pub async fn get_presigned_download_url(
        &self,
        request: &PresignedDownloadRequest,
    ) -> Result<PresignedDownloadResponse> {
        let url = format!("{}/api/v1/files/presigned/download", self.base_url);

        let auth_headers = self.auth_headers();
        let headers: Vec<(&str, &str)> =
            auth_headers.iter().map(|(k, v)| (*k, v.as_str())).collect();

        let response = self
            .http_client
            .post_json_with_headers(&url, &request, &headers)
            .await?;
        let body = String::from_utf8(response.body)
            .map_err(|e| SdkError::Parse(format!("响应编码错误: {}", e)))?;
        let result: ApiResponse<PresignedDownloadResponse> = serde_json::from_str(&body)
            .map_err(|e| SdkError::Parse(format!("解析响应失败: {}", e)))?;

        if result.code == 0 {
            result.data.ok_or_else(|| SdkError::Api {
                code: -1,
                message: "响应数据为空".to_string(),
            })
        } else {
            Err(SdkError::Api {
                code: result.code,
                message: result.message,
            })
        }
    }

    /// 初始化预签名分片上传（DirectS3 模式）
    ///
    /// 用于大文件的分片上传，一次性返回所有分片的预签名 URL
    ///
    /// # 流程
    /// 1. 客户端调用此方法获取所有分片的预签名 URL
    /// 2. 客户端并行或串行上传各个分片到 S3
    /// 3. 记录每个分片上传后 S3 返回的 ETag
    /// 4. 上传完成后调用 `confirm_direct_multipart` 确认完成
    pub async fn init_presigned_multipart(
        &self,
        request: &PresignedMultipartInitRequest,
    ) -> Result<PresignedMultipartInitResponse> {
        let url = format!("{}/api/v1/files/presigned/multipart/init", self.base_url);

        let auth_headers = self.auth_headers();
        let headers: Vec<(&str, &str)> =
            auth_headers.iter().map(|(k, v)| (*k, v.as_str())).collect();

        let response = self
            .http_client
            .post_json_with_headers(&url, &request, &headers)
            .await?;
        let body = String::from_utf8(response.body)
            .map_err(|e| SdkError::Parse(format!("响应编码错误: {}", e)))?;
        let result: ApiResponse<PresignedMultipartInitResponse> = serde_json::from_str(&body)
            .map_err(|e| SdkError::Parse(format!("解析响应失败: {}", e)))?;

        if result.code == 0 {
            result.data.ok_or_else(|| SdkError::Api {
                code: -1,
                message: "响应数据为空".to_string(),
            })
        } else {
            Err(SdkError::Api {
                code: result.code,
                message: result.message,
            })
        }
    }

    /// 确认直接上传完成（DirectS3 模式）
    ///
    /// 客户端直接上传到 S3 后调用此方法通知服务器
    pub async fn confirm_direct_upload(
        &self,
        request: &ConfirmUploadRequest,
    ) -> Result<UploadResponse> {
        let url = format!("{}/api/v1/files/presigned/confirm", self.base_url);

        let auth_headers = self.auth_headers();
        let headers: Vec<(&str, &str)> =
            auth_headers.iter().map(|(k, v)| (*k, v.as_str())).collect();

        let response = self
            .http_client
            .post_json_with_headers(&url, &request, &headers)
            .await?;
        let body = String::from_utf8(response.body)
            .map_err(|e| SdkError::Parse(format!("响应编码错误: {}", e)))?;
        let result: ApiResponse<UploadResponse> = serde_json::from_str(&body)
            .map_err(|e| SdkError::Parse(format!("解析响应失败: {}", e)))?;

        if result.code == 0 {
            result.data.ok_or_else(|| SdkError::Api {
                code: -1,
                message: "响应数据为空".to_string(),
            })
        } else {
            Err(SdkError::Api {
                code: result.code,
                message: result.message,
            })
        }
    }

    /// 确认分片上传完成（DirectS3 模式）
    ///
    /// 客户端完成所有分片上传后调用此方法通知服务器合并文件
    pub async fn confirm_direct_multipart(
        &self,
        request: &ConfirmMultipartRequest,
    ) -> Result<UploadResponse> {
        let url = format!(
            "{}/api/v1/files/presigned/multipart/complete",
            self.base_url
        );

        let auth_headers = self.auth_headers();
        let headers: Vec<(&str, &str)> =
            auth_headers.iter().map(|(k, v)| (*k, v.as_str())).collect();

        let response = self
            .http_client
            .post_json_with_headers(&url, &request, &headers)
            .await?;
        let body = String::from_utf8(response.body)
            .map_err(|e| SdkError::Parse(format!("响应编码错误: {}", e)))?;
        let result: ApiResponse<UploadResponse> = serde_json::from_str(&body)
            .map_err(|e| SdkError::Parse(format!("解析响应失败: {}", e)))?;

        if result.code == 0 {
            result.data.ok_or_else(|| SdkError::Api {
                code: -1,
                message: "响应数据为空".to_string(),
            })
        } else {
            Err(SdkError::Api {
                code: result.code,
                message: result.message,
            })
        }
    }

    /// DirectS3 模式 - 直接上传文件到 S3
    ///
    /// 完整的上传流程：
    /// 1. 获取预签名 URL
    /// 2. 直接上传到 S3
    /// 3. 确认上传完成
    ///
    /// # 参数
    /// - `data`: 文件数据（如果需要加密，应该在调用前先加密）
    /// - `filename`: 文件名
    /// - `bucket`: 存储桶
    /// - `md5`: 原始文件 MD5（用于秒传检测）
    /// - `encrypt_type`: 加密类型
    /// - `encryption_key`: 加密密钥（Base64 编码，可选）
    pub async fn upload_direct(
        &self,
        data: &[u8],
        filename: &str,
        bucket: &str,
        md5: &str,
        encrypt_type: EncryptType,
        encryption_key: Option<&str>,
    ) -> Result<UploadResponse> {
        // 1. 获取预签名 URL
        let presign_request = PresignedUploadRequest {
            bucket: bucket.to_string(),
            filename: filename.to_string(),
            size: data.len() as i64,
            md5: md5.to_string(),
            encrypt_type: Some(encrypt_type.as_str().to_string()),
            encryption_key: encryption_key.map(|k| k.to_string()),
            expires_in: None,
        };

        let presign_response = self.get_presigned_upload_url(&presign_request).await?;

        // 2. 如果需要加密，先加密数据
        let upload_data = if encrypt_type.requires_encryption() {
            if let Some(key_str) = encryption_key {
                // 解码密钥 (假设是 Base64 编码的)
                let key = BASE64
                    .decode(key_str)
                    .map_err(|e| SdkError::Validation(format!("密钥解码失败: {}", e)))?;

                let encryptor = FileEncryptor::new(encrypt_type, &key)?;
                let encrypted = encryptor.encrypt(data)?;
                serialize_encrypted(&encrypted)
            } else {
                return Err(SdkError::Validation("加密类型需要提供密钥".to_string()));
            }
        } else {
            data.to_vec()
        };

        // 3. 直接上传到 S3
        self.upload_to_s3(&presign_response.upload_url, &upload_data)
            .await?;

        // 4. 确认上传完成
        let confirm_request = ConfirmUploadRequest {
            bucket: bucket.to_string(),
            file_id: presign_response.file_id.clone(),
            size: Some(data.len() as i64),
        };

        self.confirm_direct_upload(&confirm_request).await?;

        Ok(UploadResponse {
            file_id: presign_response.file_id,
            storage_path: String::new(),
            file_size: data.len() as i64,
            md5: md5.to_string(),
        })
    }

    /// DirectS3 模式 - 从 S3 直接下载文件
    ///
    /// # 参数
    /// - `file_id`: 文件 ID
    /// - `bucket`: 存储桶
    /// - `encryption_key`: 解密密钥（如果文件已加密）
    pub async fn download_direct(
        &self,
        file_id: &str,
        bucket: &str,
        encryption_key: Option<&[u8]>,
    ) -> Result<DownloadResult> {
        // 1. 获取下载 URL
        let presign_request = PresignedDownloadRequest {
            bucket: bucket.to_string(),
            file_id: file_id.to_string(),
            expires_in: None,
        };

        let presign_response = self.get_presigned_download_url(&presign_request).await?;

        // 2. 从 S3 下载
        let data = self
            .download_from_s3(&presign_response.download_url)
            .await?;

        // 3. 如果需要解密
        let parsed = ParsedFileId::parse(file_id);
        let plaintext = if let Some(parsed) = &parsed {
            if parsed.encrypt_type.requires_encryption() {
                if let Some(key) = encryption_key {
                    let encryptor = FileEncryptor::new(parsed.encrypt_type, key)?;

                    // 支持多部分解密 (Multipart Upload)
                    // 循环读取并解密所有加密块
                    let mut decrypted_data = Vec::new();
                    let mut offset = 0;

                    while offset < data.len() {
                        // 尝试解密一个块
                        let (encrypted, consumed) =
                            crate::crypto::deserialize_encrypted_with_len(&data[offset..])?;
                        let decrypted = encryptor.decrypt(&encrypted)?;
                        decrypted_data.extend_from_slice(&decrypted.plaintext);
                        offset += consumed;
                    }

                    decrypted_data
                } else {
                    return Err(SdkError::Validation(
                        "文件已加密，需要提供解密密钥".to_string(),
                    ));
                }
            } else {
                data
            }
        } else {
            data
        };

        Ok(DownloadResult {
            data: plaintext,
            content_type: None,
            is_partial: false,
            range: None,
        })
    }

    /// 上传数据到 S3 预签名 URL
    async fn upload_to_s3(&self, presigned_url: &str, data: &[u8]) -> Result<()> {
        self.http_client.put_bytes(presigned_url, data).await?;
        Ok(())
    }

    /// 从 S3 URL 下载数据
    async fn download_from_s3(&self, url: &str) -> Result<Vec<u8>> {
        self.http_client.get_bytes(url).await
    }
}

/// 验证响应范围和字节数，允许服务端将结束位置截到文件末尾。
#[cfg(not(target_arch = "wasm32"))]
fn verified_range(
    response: &HttpResponse,
    requested_start: i64,
    requested_end: i64,
) -> Option<(i64, i64, i64)> {
    let value = response
        .headers
        .get("content-range")?
        .strip_prefix("bytes ")?;
    let (interval, total) = value.split_once('/')?;
    let (start, end) = interval.split_once('-')?;
    let (start, end, total) = (
        start.parse::<i64>().ok()?,
        end.parse::<i64>().ok()?,
        total.parse::<i64>().ok()?,
    );
    if start != requested_start
        || end < start
        || total <= end
        || end != requested_end.min(total - 1)
    {
        return None;
    }
    (usize::try_from(end - start + 1).ok()? == response.body.len()).then_some((start, end, total))
}

/// 分片上传器
#[cfg(not(target_arch = "wasm32"))]
pub struct MultipartUploader {
    http_client: SimpleHttpClient,
    base_url: String,
    file_id: String,
    upload_id: String,
    bucket: String,
    total_parts: i32,
    uploaded_parts: Vec<PartInfo>,
    chunk_size: usize,
    auth_token: Option<String>,
    app_id: i64,
    encrypt_type: EncryptType,
    encryption_key: Option<String>,
}

#[cfg(not(target_arch = "wasm32"))]
impl MultipartUploader {
    /// 初始化分片上传
    pub async fn init(
        base_url: &str,
        bucket: &str,
        filename: &str,
        total_size: usize,
        encrypt_type: EncryptType,
    ) -> Result<Self> {
        Self::init_with_options_with_app_id(
            base_url,
            bucket,
            filename,
            total_size,
            encrypt_type,
            None,
            None,
            None,
            0,
        )
        .await
    }

    /// 初始化分片上传（带认证）
    pub async fn init_with_auth(
        base_url: &str,
        bucket: &str,
        filename: &str,
        total_size: usize,
        encrypt_type: EncryptType,
        auth_token: Option<String>,
    ) -> Result<Self> {
        Self::init_with_options_with_app_id(
            base_url,
            bucket,
            filename,
            total_size,
            encrypt_type,
            None,
            None,
            auth_token,
            0,
        )
        .await
    }

    /// 初始化分片上传（带完整选项）
    pub async fn init_with_options(
        base_url: &str,
        bucket: &str,
        filename: &str,
        total_size: usize,
        encrypt_type: EncryptType,
        md5: Option<String>,
        encryption_key: Option<String>,
        auth_token: Option<String>,
    ) -> Result<Self> {
        Self::init_with_options_with_app_id(
            base_url,
            bucket,
            filename,
            total_size,
            encrypt_type,
            md5,
            encryption_key,
            auth_token,
            0,
        )
        .await
    }

    /// 初始化分片上传（带完整选项和 app_id）
    pub async fn init_with_options_with_app_id(
        base_url: &str,
        bucket: &str,
        filename: &str,
        total_size: usize,
        encrypt_type: EncryptType,
        md5: Option<String>,
        encryption_key: Option<String>,
        auth_token: Option<String>,
        app_id: i64,
    ) -> Result<Self> {
        let http_client = SimpleHttpClient::new();
        let chunk_size = DEFAULT_CHUNK_SIZE;
        let app_id = app_id.max(0);

        let url = format!("{}/api/v1/files/multipart/init", base_url);
        let request = InitMultipartRequest {
            bucket: bucket.to_string(),
            filename: filename.to_string(),
            size: total_size as i64,
            encrypt_type: encrypt_type.as_str().to_string(),
            md5,
        };

        // 构建认证 headers
        let mut auth_headers = vec![("X-App-Id", app_id.to_string())];
        if let Some(token) = &auth_token {
            auth_headers.push(("Authorization", format!("Bearer {}", token)));
        }
        let headers: Vec<(&str, &str)> =
            auth_headers.iter().map(|(k, v)| (*k, v.as_str())).collect();

        let response = http_client
            .post_json_with_headers(&url, &request, &headers)
            .await?;
        let body = String::from_utf8(response.body)
            .map_err(|e| SdkError::Parse(format!("响应编码错误: {}", e)))?;
        let result: ApiResponse<InitMultipartResponse> = serde_json::from_str(&body)
            .map_err(|e| SdkError::Parse(format!("解析响应失败: {}", e)))?;

        if result.code != 0 {
            return Err(SdkError::Api {
                code: result.code,
                message: result.message,
            });
        }

        let init_response = result.data.ok_or_else(|| SdkError::Api {
            code: -1,
            message: "响应数据为空".to_string(),
        })?;

        Ok(Self {
            http_client,
            base_url: base_url.to_string(),
            file_id: init_response.file_id,
            upload_id: init_response.upload_id,
            bucket: bucket.to_string(),
            total_parts: init_response.total_parts,
            uploaded_parts: Vec::new(),
            chunk_size,
            auth_token,
            app_id,
            encrypt_type,
            encryption_key,
        })
    }

    /// 恢复分片上传
    pub fn resume(
        base_url: &str,
        bucket: &str,
        file_id: &str,
        upload_id: &str,
        total_parts: i32,
        uploaded_parts: Vec<PartInfo>,
        encrypt_type: EncryptType,
        encryption_key: Option<String>,
        auth_token: Option<String>,
    ) -> Self {
        Self::resume_with_app_id(
            base_url,
            bucket,
            file_id,
            upload_id,
            total_parts,
            uploaded_parts,
            encrypt_type,
            encryption_key,
            auth_token,
            0,
        )
    }

    /// 恢复分片上传（带 app_id）
    pub fn resume_with_app_id(
        base_url: &str,
        bucket: &str,
        file_id: &str,
        upload_id: &str,
        total_parts: i32,
        uploaded_parts: Vec<PartInfo>,
        encrypt_type: EncryptType,
        encryption_key: Option<String>,
        auth_token: Option<String>,
        app_id: i64,
    ) -> Self {
        Self {
            http_client: SimpleHttpClient::new(),
            base_url: base_url.to_string(),
            file_id: file_id.to_string(),
            upload_id: upload_id.to_string(),
            bucket: bucket.to_string(),
            total_parts,
            uploaded_parts,
            chunk_size: DEFAULT_CHUNK_SIZE,
            auth_token,
            app_id: app_id.max(0),
            encrypt_type,
            encryption_key,
        }
    }

    /// 设置加密密钥
    pub fn with_encryption_key(mut self, key: &str) -> Self {
        self.encryption_key = Some(key.to_string());
        self
    }

    /// 获取认证 headers
    fn auth_headers(&self) -> Vec<(&str, String)> {
        let mut headers = vec![("X-App-Id", self.app_id.max(0).to_string())];
        if let Some(token) = &self.auth_token {
            headers.push(("Authorization", format!("Bearer {}", token)));
        }
        headers
    }

    /// 获取文件ID
    pub fn file_id(&self) -> &str {
        &self.file_id
    }

    /// 获取上传ID
    pub fn upload_id(&self) -> &str {
        &self.upload_id
    }

    /// 获取总分片数
    pub fn total_parts(&self) -> i32 {
        self.total_parts
    }

    /// 获取已上传分片数
    pub fn uploaded_count(&self) -> usize {
        self.uploaded_parts.len()
    }

    /// 获取已上传分片列表
    pub fn get_uploaded_parts(&self) -> &[PartInfo] {
        &self.uploaded_parts
    }

    /// 获取分片大小
    pub fn chunk_size(&self) -> usize {
        self.chunk_size
    }

    /// 上传分片
    pub async fn upload_part(&mut self, part_number: i32, data: &[u8]) -> Result<PartInfo> {
        let url = format!("{}/api/v1/files/multipart/upload", self.base_url);

        // 构建认证 headers
        let auth_headers = self.auth_headers();
        let headers: Vec<(&str, &str)> =
            auth_headers.iter().map(|(k, v)| (*k, v.as_str())).collect();

        // 如果需要加密，先加密数据
        let upload_data = if self.encrypt_type.requires_encryption() {
            if let Some(key_str) = &self.encryption_key {
                // 解码密钥 (假设是 Base64 编码的)
                let key = BASE64
                    .decode(key_str)
                    .map_err(|e| SdkError::Validation(format!("密钥解码失败: {}", e)))?;

                let encryptor = FileEncryptor::new(self.encrypt_type, &key)?;
                let encrypted = encryptor.encrypt(data)?;
                serialize_encrypted(&encrypted)
            } else {
                return Err(SdkError::Validation("加密类型需要提供密钥".to_string()));
            }
        } else {
            data.to_vec()
        };

        let response = self
            .http_client
            .upload_multipart_with_headers(
                &url,
                &upload_data,
                "file",
                &[
                    ("file_id", &self.file_id),
                    ("upload_id", &self.upload_id),
                    ("part_number", &part_number.to_string()),
                ],
                &headers,
            )
            .await?;

        let body = String::from_utf8(response.body)
            .map_err(|e| SdkError::Parse(format!("响应编码错误: {}", e)))?;
        let result: ApiResponse<UploadPartResponse> = serde_json::from_str(&body)
            .map_err(|e| SdkError::Parse(format!("解析响应失败: {}", e)))?;

        if result.code != 0 {
            return Err(SdkError::Api {
                code: result.code,
                message: result.message,
            });
        }

        let part_response = result.data.ok_or_else(|| SdkError::Api {
            code: -1,
            message: "响应数据为空".to_string(),
        })?;

        let part_info = PartInfo {
            part_number: part_response.part_number,
            etag: part_response.etag,
            size: Some(upload_data.len() as i64),
        };

        self.uploaded_parts.push(part_info.clone());
        Ok(part_info)
    }

    /// 上传整个文件的所有分片
    pub async fn upload_all(&mut self, data: &[u8]) -> Result<()> {
        let chunks: Vec<_> = data.chunks(self.chunk_size).collect();

        for (i, chunk) in chunks.iter().enumerate() {
            let part_number = (i + 1) as i32;
            self.upload_part(part_number, chunk).await?;
        }

        Ok(())
    }

    /// 完成分片上传
    pub async fn complete(self) -> Result<CompleteMultipartResponse> {
        // 构建认证 headers
        let mut auth_headers = vec![("X-App-Id", self.app_id.max(0).to_string())];
        if let Some(token) = &self.auth_token {
            auth_headers.push(("Authorization", format!("Bearer {}", token)));
        }
        let headers: Vec<(&str, &str)> =
            auth_headers.iter().map(|(k, v)| (*k, v.as_str())).collect();

        let url = format!("{}/api/v1/files/multipart/complete", self.base_url);
        let request = CompleteMultipartRequest {
            file_id: self.file_id,
            upload_id: self.upload_id,
            bucket: self.bucket,
            parts: self.uploaded_parts,
        };

        let response = self
            .http_client
            .post_json_with_headers(&url, &request, &headers)
            .await?;
        let body = String::from_utf8(response.body)
            .map_err(|e| SdkError::Parse(format!("响应编码错误: {}", e)))?;
        let result: ApiResponse<CompleteMultipartResponse> = serde_json::from_str(&body)
            .map_err(|e| SdkError::Parse(format!("解析响应失败: {}", e)))?;

        if result.code == 0 {
            result.data.ok_or_else(|| SdkError::Api {
                code: -1,
                message: "响应数据为空".to_string(),
            })
        } else {
            Err(SdkError::Api {
                code: result.code,
                message: result.message,
            })
        }
    }

    /// 取消分片上传
    pub async fn abort(self) -> Result<()> {
        // 构建认证 headers
        let mut auth_headers = vec![("X-App-Id", self.app_id.max(0).to_string())];
        if let Some(token) = &self.auth_token {
            auth_headers.push(("Authorization", format!("Bearer {}", token)));
        }
        let headers: Vec<(&str, &str)> =
            auth_headers.iter().map(|(k, v)| (*k, v.as_str())).collect();

        let url = format!("{}/api/v1/files/multipart/abort", self.base_url);
        let request = AbortMultipartRequest {
            file_id: self.file_id,
            upload_id: self.upload_id,
            bucket: self.bucket,
        };

        let response = self
            .http_client
            .post_json_with_headers(&url, &request, &headers)
            .await?;
        let body = String::from_utf8(response.body)
            .map_err(|e| SdkError::Parse(format!("响应编码错误: {}", e)))?;
        let result: ApiResponse<()> = serde_json::from_str(&body)
            .map_err(|e| SdkError::Parse(format!("解析响应失败: {}", e)))?;

        if result.code == 0 {
            Ok(())
        } else {
            Err(SdkError::Api {
                code: result.code,
                message: result.message,
            })
        }
    }
}

/// API 响应包装
#[derive(Debug, serde::Deserialize)]
#[allow(dead_code)]
struct ApiResponse<T> {
    code: i32,
    message: String,
    data: Option<T>,
}

// ============================================================================
// 断点续传下载器
// ============================================================================

/// 断点续传下载器
///
/// 支持加密文件的分片下载和解密
#[cfg(not(target_arch = "wasm32"))]
pub struct ResumableDownloader {
    client: FileClient,
    file_id: String,
    bucket: String,
    total_size: i64,
    chunk_size: usize,
    downloaded_chunks: Vec<(i64, i64, Vec<u8>)>, // (start, end, data)
}

#[cfg(not(target_arch = "wasm32"))]
impl ResumableDownloader {
    /// 创建断点续传下载器
    pub fn new(
        base_url: &str,
        file_id: &str,
        bucket: &str,
        total_size: i64,
        auth_token: Option<String>,
    ) -> Self {
        Self::new_with_app_id(base_url, file_id, bucket, total_size, auth_token, 0)
    }

    /// 创建断点续传下载器（带 app_id）
    pub fn new_with_app_id(
        base_url: &str,
        file_id: &str,
        bucket: &str,
        total_size: i64,
        auth_token: Option<String>,
        app_id: i64,
    ) -> Self {
        let mut client = FileClient::new(base_url.to_string());
        client.set_app_id(app_id);
        if let Some(token) = auth_token {
            client.set_auth_token(token);
        }
        Self {
            client,
            file_id: file_id.to_string(),
            bucket: bucket.to_string(),
            total_size,
            chunk_size: DEFAULT_CHUNK_SIZE,
            downloaded_chunks: Vec::new(),
        }
    }

    /// 设置分片大小
    pub fn with_chunk_size(mut self, chunk_size: usize) -> Self {
        self.chunk_size = chunk_size;
        self
    }

    /// 获取已下载的字节数
    pub fn downloaded_bytes(&self) -> i64 {
        self.downloaded_chunks
            .iter()
            .map(|(_, _, data)| data.len() as i64)
            .sum()
    }

    /// 获取下载进度 (0.0 - 1.0)
    pub fn progress(&self) -> f64 {
        if self.total_size == 0 {
            return 1.0;
        }
        self.downloaded_bytes() as f64 / self.total_size as f64
    }

    /// 下载下一个分片
    pub async fn download_next_chunk(&mut self) -> Result<Option<usize>> {
        let chunk_size = i64::try_from(self.chunk_size)
            .ok()
            .filter(|size| *size > 0)
            .ok_or_else(|| SdkError::Validation("无效的下载分片大小".into()))?;
        let downloaded = self.downloaded_bytes();
        if downloaded >= self.total_size {
            return Ok(None); // 下载完成
        }

        let start = downloaded;
        let end = start + (self.total_size - start).min(chunk_size) - 1;
        let response = self
            .client
            .download_range_from_bucket(&self.file_id, &self.bucket, start, end)
            .await?;
        if response.range != Some((start, end, self.total_size)) {
            return Err(SdkError::Parse("文件范围与续传状态不符".into()));
        }
        let data = response.data;
        let chunk_size = data.len();

        self.downloaded_chunks.push((start, end, data));

        Ok(Some(chunk_size))
    }

    /// 下载所有剩余分片
    pub async fn download_all(&mut self) -> Result<()> {
        while self.download_next_chunk().await?.is_some() {}
        Ok(())
    }

    /// 获取完整数据（不解密）
    pub fn get_raw_data(&self) -> Vec<u8> {
        // 按 start 排序后合并
        let mut sorted_chunks = self.downloaded_chunks.clone();
        sorted_chunks.sort_by_key(|(start, _, _)| *start);

        let mut result = Vec::with_capacity(self.total_size as usize);
        for (_, _, data) in sorted_chunks {
            result.extend(data);
        }
        result
    }

    /// 获取完整数据并解密
    ///
    /// 对于加密文件，必须下载完整数据后才能解密
    pub fn get_decrypted_data(&self, encryption_key: Option<&[u8]>) -> Result<Vec<u8>> {
        let raw_data = self.get_raw_data();

        // 解析文件ID获取加密类型
        let parsed = ParsedFileId::parse(&self.file_id);

        if let Some(parsed) = &parsed {
            if parsed.encrypt_type.requires_encryption() {
                if let Some(key) = encryption_key {
                    let encryptor = FileEncryptor::new(parsed.encrypt_type, key)?;
                    let encrypted = deserialize_encrypted(&raw_data)?;
                    let decrypted = encryptor.decrypt(&encrypted)?;
                    Ok(decrypted.plaintext)
                } else {
                    Err(SdkError::Validation(
                        "文件已加密，需要提供解密密钥".to_string(),
                    ))
                }
            } else {
                Ok(raw_data)
            }
        } else {
            // 无法解析文件ID，返回原始数据
            Ok(raw_data)
        }
    }

    /// 重置下载进度
    pub fn reset(&mut self) {
        self.downloaded_chunks.clear();
    }

    /// 检查是否下载完成
    pub fn is_complete(&self) -> bool {
        self.downloaded_bytes() >= self.total_size
    }
}

// ============================================================================
// DirectS3 模式分片上传器
// ============================================================================

/// DirectS3 模式分片上传器
///
/// 用于 DirectS3 模式下的大文件分片上传
///
/// # 使用流程
/// 1. 调用 `init` 获取所有分片的预签名 URL
/// 2. 使用 `upload_part` 上传各个分片（可并行）
/// 3. 所有分片上传完成后调用 `complete` 完成上传
#[cfg(not(target_arch = "wasm32"))]
pub struct DirectS3MultipartUploader {
    http_client: SimpleHttpClient,
    base_url: String,
    file_id: String,
    upload_id: String,
    bucket: String,
    part_urls: Vec<PresignedPartUrl>,
    chunk_size: usize,
    uploaded_parts: Vec<ConfirmPartInfo>,
    auth_token: Option<String>,
    app_id: i64,
    encrypt_type: EncryptType,
    encryption_key: Option<String>,
}

#[cfg(not(target_arch = "wasm32"))]
impl DirectS3MultipartUploader {
    /// 初始化 DirectS3 分片上传
    pub async fn init(
        base_url: &str,
        bucket: &str,
        filename: &str,
        total_size: usize,
        encrypt_type: EncryptType,
        auth_token: Option<String>,
    ) -> Result<Self> {
        Self::init_with_options_with_app_id(
            base_url,
            bucket,
            filename,
            total_size,
            encrypt_type,
            None,
            None,
            auth_token,
            0,
        )
        .await
    }

    /// 初始化 DirectS3 分片上传（带完整选项）
    pub async fn init_with_options(
        base_url: &str,
        bucket: &str,
        filename: &str,
        total_size: usize,
        encrypt_type: EncryptType,
        md5: Option<String>,
        encryption_key: Option<String>,
        auth_token: Option<String>,
    ) -> Result<Self> {
        Self::init_with_options_with_app_id(
            base_url,
            bucket,
            filename,
            total_size,
            encrypt_type,
            md5,
            encryption_key,
            auth_token,
            0,
        )
        .await
    }

    /// 初始化 DirectS3 分片上传（带完整选项和 app_id）
    pub async fn init_with_options_with_app_id(
        base_url: &str,
        bucket: &str,
        filename: &str,
        total_size: usize,
        encrypt_type: EncryptType,
        md5: Option<String>,
        encryption_key: Option<String>,
        auth_token: Option<String>,
        app_id: i64,
    ) -> Result<Self> {
        let http_client = SimpleHttpClient::new();
        let app_id = app_id.max(0);
        let file_client = FileClient {
            http_client: http_client.clone(),
            base_url: base_url.to_string(),
            auth_token: auth_token.clone(),
            app_id,
        };

        let request = PresignedMultipartInitRequest {
            bucket: bucket.to_string(),
            filename: filename.to_string(),
            size: total_size as i64,
            md5,
            encrypt_type: Some(encrypt_type.as_str().to_string()),
            encryption_key: encryption_key.clone(),
            expires_in: None,
        };

        let response = file_client.init_presigned_multipart(&request).await?;

        Ok(Self {
            http_client,
            base_url: base_url.to_string(),
            file_id: response.file_id,
            upload_id: response.upload_id,
            bucket: bucket.to_string(),
            part_urls: response.part_urls,
            chunk_size: response.chunk_size as usize,
            uploaded_parts: Vec::new(),
            auth_token,
            app_id,
            encrypt_type,
            encryption_key,
        })
    }

    /// 获取文件ID
    pub fn file_id(&self) -> &str {
        &self.file_id
    }

    /// 获取上传ID
    pub fn upload_id(&self) -> &str {
        &self.upload_id
    }

    /// 获取总分片数
    pub fn total_parts(&self) -> usize {
        self.part_urls.len()
    }

    /// 获取已上传分片数
    pub fn uploaded_count(&self) -> usize {
        self.uploaded_parts.len()
    }

    /// 获取分片大小
    pub fn chunk_size(&self) -> usize {
        self.chunk_size
    }

    /// 获取指定分片的预签名 URL
    pub fn get_part_url(&self, part_number: i32) -> Option<&PresignedPartUrl> {
        self.part_urls.iter().find(|p| p.part_number == part_number)
    }

    /// 上传单个分片到 S3
    ///
    /// 返回 S3 返回的 ETag，需要保存用于最终确认
    pub async fn upload_part(&mut self, part_number: i32, data: &[u8]) -> Result<String> {
        let part_url = self
            .get_part_url(part_number)
            .ok_or_else(|| SdkError::validation(format!("分片编号 {} 不存在", part_number)))?;

        // 如果需要加密，先加密数据
        let upload_data = if self.encrypt_type.requires_encryption() {
            if let Some(key_str) = &self.encryption_key {
                // 解码密钥 (假设是 Base64 编码的)
                let key = BASE64
                    .decode(key_str)
                    .map_err(|e| SdkError::Validation(format!("密钥解码失败: {}", e)))?;

                let encryptor = FileEncryptor::new(self.encrypt_type, &key)?;
                let encrypted = encryptor.encrypt(data)?;
                serialize_encrypted(&encrypted)
            } else {
                return Err(SdkError::Validation("加密类型需要提供密钥".to_string()));
            }
        } else {
            data.to_vec()
        };

        let response = self
            .http_client
            .put_bytes(&part_url.upload_url, &upload_data)
            .await?;

        // Strip HTTP ETag quotes for the existing confirmation DTO.
        let etag = response
            .headers
            .get("etag")
            .map(|value| value.trim_matches('"').to_owned())
            .unwrap_or_else(|| format!("part-{part_number}"));

        self.uploaded_parts.push(ConfirmPartInfo {
            part_number,
            etag: etag.clone(),
        });
        Ok(etag)
    }

    /// 上传整个文件的所有分片
    pub async fn upload_all(&mut self, data: &[u8]) -> Result<()> {
        let chunks: Vec<_> = data.chunks(self.chunk_size).collect();

        for (i, chunk) in chunks.iter().enumerate() {
            let part_number = (i + 1) as i32;
            self.upload_part(part_number, chunk).await?;
        }

        Ok(())
    }

    /// 完成分片上传
    pub async fn complete(self) -> Result<UploadResponse> {
        let file_client = FileClient {
            http_client: self.http_client,
            base_url: self.base_url.clone(),
            auth_token: self.auth_token.clone(),
            app_id: self.app_id,
        };

        let request = ConfirmMultipartRequest {
            bucket: self.bucket,
            file_id: self.file_id,
            upload_id: self.upload_id,
            parts: self.uploaded_parts,
        };

        file_client.confirm_direct_multipart(&request).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_chunk_calculation() {
        let total_size = 12 * 1024 * 1024; // 12MB
        let chunk_size = DEFAULT_CHUNK_SIZE; // 5MB
        let total_parts = ((total_size + chunk_size - 1) / chunk_size) as i32;
        assert_eq!(total_parts, 3);
    }
}

#[cfg(target_arch = "wasm32")]
impl FileClient {
    pub fn new(base_url: String) -> Self {
        Self {
            http_client: SimpleHttpClient::new(),
            base_url: base_url.trim_end_matches('/').to_string(),
            auth_token: None,
            app_id: 0,
        }
    }

    pub fn set_auth_token(&mut self, token: String) {
        if token.starts_with("Bearer ") {
            self.auth_token = Some(token);
        } else {
            self.auth_token = Some(format!("Bearer {}", token));
        }
    }

    pub fn set_app_id(&mut self, app_id: i64) {
        self.app_id = app_id.max(0);
    }

    pub fn app_id(&self) -> i64 {
        self.app_id
    }

    fn get_headers(&self) -> Vec<(String, String)> {
        let mut headers = vec![("X-App-Id".to_string(), self.app_id.max(0).to_string())];
        if let Some(token) = &self.auth_token {
            headers.push(("Authorization".to_string(), token.clone()));
        }
        headers
    }

    pub async fn download(
        &self,
        file_id: &str,
        encryption_key: Option<&[u8]>,
    ) -> Result<DownloadResult> {
        self.download_from_bucket(file_id, "public", encryption_key)
            .await
    }

    pub async fn download_from_bucket(
        &self,
        file_id: &str,
        bucket: &str,
        encryption_key: Option<&[u8]>,
    ) -> Result<DownloadResult> {
        let url = format!(
            "{}/api/v1/file-download/{}?bucket={}",
            self.base_url, file_id, bucket
        );
        let headers_vec = self.get_headers();
        let headers: Vec<(&str, &str)> = headers_vec
            .iter()
            .map(|(k, v)| (k.as_str(), v.as_str()))
            .collect();

        let data = self
            .http_client
            .get_bytes_with_headers(&url, &headers)
            .await?;

        // Decryption logic
        use crate::crypto::{deserialize_encrypted_with_len, FileEncryptor};
        use crate::file_models::ParsedFileId;

        let parsed = ParsedFileId::parse(file_id);

        let final_data = if let Some(parsed) = &parsed {
            if parsed.encrypt_type.requires_encryption() {
                if let Some(key) = encryption_key {
                    let encryptor = FileEncryptor::new(parsed.encrypt_type, key)?;

                    let mut decrypted_data = Vec::new();
                    let mut offset = 0;
                    // Handle potential empty data
                    if data.is_empty() {
                        return Ok(DownloadResult {
                            data: Vec::new(),
                            content_type: Some("application/octet-stream".to_string()),
                            is_partial: false,
                            range: None,
                        });
                    }

                    while offset < data.len() {
                        if offset >= data.len() {
                            break;
                        }
                        let (encrypted, consumed) =
                            deserialize_encrypted_with_len(&data[offset..])?;
                        let decrypted = encryptor.decrypt(&encrypted)?;
                        decrypted_data.extend_from_slice(&decrypted.plaintext);
                        offset += consumed;
                    }
                    decrypted_data
                } else {
                    return Err(SdkError::Validation(
                        "File is encrypted but no key provided".to_string(),
                    ));
                }
            } else {
                data
            }
        } else {
            data
        };

        Ok(DownloadResult {
            data: final_data,
            is_partial: false,
            range: None,
            content_type: Some("application/octet-stream".to_string()),
        })
    }

    pub async fn get_fs_config(&self) -> Result<FsConfigResponse> {
        let url = format!("{}/api/v1/system/fs-config", self.base_url);
        let headers_vec = self.get_headers();
        let headers: Vec<(&str, &str)> = headers_vec
            .iter()
            .map(|(k, v)| (k.as_str(), v.as_str()))
            .collect();
        let response = self.http_client.get_with_headers(&url, &headers).await?;
        let config: FsConfigResponse = serde_json::from_slice(&response.body)
            .map_err(|e| SdkError::Serialization(e.to_string()))?;
        Ok(config)
    }

    pub async fn upload(
        &self,
        data: &[u8],
        filename: &str,
        bucket: &str,
        encrypt_type: EncryptType,
        encryption_key: Option<&[u8]>,
    ) -> Result<UploadResponse> {
        use crate::crypto::{serialize_encrypted, FileEncryptor};

        let final_data = if encrypt_type.requires_encryption() {
            if let Some(key) = encryption_key {
                let encryptor = FileEncryptor::new(encrypt_type, key)?;
                let encrypted_data = encryptor.encrypt(data)?;
                serialize_encrypted(&encrypted_data)
            } else {
                return Err(SdkError::Validation(
                    "File requires encryption but key is missing".to_string(),
                ));
            }
        } else {
            data.to_vec()
        };

        let url = format!("{}/api/v1/files/upload", self.base_url);
        let headers_vec = self.get_headers();
        let headers: Vec<(&str, &str)> = headers_vec
            .iter()
            .map(|(k, v)| (k.as_str(), v.as_str()))
            .collect();
        let encrypt_type_str = encrypt_type.as_u8().to_string();

        let key_base64 = if let Some(key) = encryption_key {
            use base64::{engine::general_purpose::STANDARD, Engine as _};
            Some(STANDARD.encode(key))
        } else {
            None
        };

        let mut fields = vec![
            ("bucket", bucket),
            ("encrypt_type", encrypt_type_str.as_str()),
        ];

        if let Some(ref k) = key_base64 {
            fields.push(("encryption_key", k.as_str()));
        }

        let response = self
            .http_client
            .upload_multipart_with_headers(&url, &final_data, filename, &fields, &headers)
            .await?;
        let result: ApiResponse<UploadResponse> = serde_json::from_slice(&response.body)
            .map_err(|e| SdkError::Serialization(e.to_string()))?;

        if result.code == 0 {
            result.data.ok_or_else(|| SdkError::Api {
                code: -1,
                message: "Upload response data is empty".to_string(),
            })
        } else {
            Err(SdkError::Api {
                code: result.code,
                message: result.message,
            })
        }
    }

    pub async fn get_base_url(&self) -> String {
        self.base_url.clone()
    }

    pub async fn get_auth_token(&self) -> Option<String> {
        self.auth_token.clone()
    }
}
