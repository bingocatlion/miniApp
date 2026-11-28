//! HTTP客户端抽象层
//!
//! 原生 Reqwest 与浏览器 Fetch 实现异步传输。尚未迁移的旧接口仍用 ureq。

use crate::errors::{Result, SdkError};
use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

#[cfg(not(target_arch = "wasm32"))]
use std::{
    io::Read,
    sync::{Arc, OnceLock},
    time::Duration,
};

/// HTTP方法
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HttpMethod {
    GET,
    POST,
    PUT,
    DELETE,
    PATCH,
}

impl HttpMethod {
    pub fn as_str(&self) -> &str {
        match self {
            Self::GET => "GET",
            Self::POST => "POST",
            Self::PUT => "PUT",
            Self::DELETE => "DELETE",
            Self::PATCH => "PATCH",
        }
    }
}

/// HTTP请求
#[derive(Debug, Clone)]
pub struct HttpRequest {
    pub method: HttpMethod,
    pub url: String,
    pub headers: HashMap<String, String>,
    pub body: Option<Vec<u8>>,
}

impl HttpRequest {
    pub fn new(method: HttpMethod, url: String) -> Self {
        Self {
            method,
            url,
            headers: HashMap::new(),
            body: None,
        }
    }

    pub fn with_header(mut self, key: String, value: String) -> Self {
        self.headers.insert(key, value);
        self
    }

    pub fn with_json_body<T: Serialize>(mut self, data: &T) -> Result<Self> {
        let json = serde_json::to_vec(data).map_err(|e| SdkError::Serialization(e.to_string()))?;
        self.body = Some(json);
        self.headers
            .insert("Content-Type".to_string(), "application/json".to_string());
        Ok(self)
    }

    pub fn with_bearer_token(mut self, token: &str) -> Self {
        self.headers
            .insert("Authorization".to_string(), format!("Bearer {}", token));
        self
    }
}

/// HTTP响应
#[derive(Debug, Clone)]
pub struct HttpResponse {
    pub status: u16,
    pub headers: HashMap<String, String>,
    pub body: Vec<u8>,
}

impl HttpResponse {
    pub fn json<T: for<'de> Deserialize<'de>>(&self) -> Result<T> {
        serde_json::from_slice(&self.body).map_err(|e| SdkError::Serialization(e.to_string()))
    }

    pub fn text(&self) -> Result<String> {
        String::from_utf8(self.body.clone()).map_err(|e| SdkError::Serialization(e.to_string()))
    }

    pub fn is_success(&self) -> bool {
        self.status >= 200 && self.status < 300
    }
}

/// HTTP客户端trait
#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
pub trait HttpClient: Send + Sync {
    /// 发送HTTP请求
    async fn request(&self, request: HttpRequest) -> Result<HttpResponse>;

    /// GET请求
    async fn get(&self, url: String, headers: HashMap<String, String>) -> Result<HttpResponse> {
        let mut req = HttpRequest::new(HttpMethod::GET, url);
        req.headers = headers;
        self.request(req).await
    }

    /// POST请求
    async fn post(
        &self,
        url: String,
        headers: HashMap<String, String>,
        body: Vec<u8>,
    ) -> Result<HttpResponse> {
        let mut req = HttpRequest::new(HttpMethod::POST, url);
        req.headers = headers;
        req.body = Some(body);
        self.request(req).await
    }
}

/// API客户端
pub struct ApiClient {
    base_url: String,
    http_client: Box<dyn HttpClient>,
}

impl ApiClient {
    pub fn new(base_url: String, http_client: Box<dyn HttpClient>) -> Self {
        Self {
            base_url,
            http_client,
        }
    }

    pub fn build_url(&self, path: &str) -> String {
        format!("{}{}", self.base_url.trim_end_matches('/'), path)
    }

    pub async fn request(&self, request: HttpRequest) -> Result<HttpResponse> {
        self.http_client.request(request).await
    }
}

/// 基于ureq库的简单HTTP客户端实现（仅在非WASM环境可用）
#[cfg(not(target_arch = "wasm32"))]
#[derive(Clone)]
pub struct SimpleHttpClient {
    agent: ureq::Agent,
    async_client: Arc<OnceLock<std::result::Result<reqwest::Client, String>>>,
}

#[cfg(not(target_arch = "wasm32"))]
impl SimpleHttpClient {
    pub fn new() -> Self {
        Self {
            agent: ureq::AgentBuilder::new()
                .timeout_read(std::time::Duration::from_secs(30))
                .timeout_write(std::time::Duration::from_secs(30))
                .build(),
            async_client: Arc::default(),
        }
    }

    /// 发送同步HTTP请求
    pub fn request_sync(&self, request: &HttpRequest) -> Result<HttpResponse> {
        let mut req = match request.method {
            HttpMethod::GET => self.agent.get(&request.url),
            HttpMethod::POST => self.agent.post(&request.url),
            HttpMethod::PUT => self.agent.put(&request.url),
            HttpMethod::DELETE => self.agent.delete(&request.url),
            HttpMethod::PATCH => self.agent.request("PATCH", &request.url),
        };

        // 添加headers
        for (key, value) in &request.headers {
            req = req.set(key, value);
        }

        // 发送请求
        let response = if let Some(body) = &request.body {
            req.send_bytes(body)
        } else {
            req.call()
        };

        match response {
            Ok(resp) => {
                let status = resp.status();
                let mut headers = HashMap::new();

                // 读取常见headers
                for name in ["content-type", "content-length", "authorization"] {
                    if let Some(value) = resp.header(name) {
                        headers.insert(name.to_string(), value.to_string());
                    }
                }

                // 读取body
                let body = resp
                    .into_string()
                    .map_err(|e| SdkError::network(format!("Failed to read response body: {}", e)))?
                    .into_bytes();

                Ok(HttpResponse {
                    status,
                    headers,
                    body,
                })
            }
            Err(ureq::Error::Status(code, resp)) => {
                let body = resp.into_string().unwrap_or_default().into_bytes();
                Ok(HttpResponse {
                    status: code,
                    headers: HashMap::new(),
                    body,
                })
            }
            Err(e) => Err(SdkError::network(format!("HTTP request failed: {}", e))),
        }
    }

    /// GET请求便捷方法
    pub fn get(&self, url: &str) -> Result<HttpResponse> {
        let request = HttpRequest::new(HttpMethod::GET, url.to_string());
        self.request_sync(&request)
    }

    /// GET请求便捷方法（带自定义 headers）
    pub fn get_with_headers(&self, url: &str, headers: &[(&str, &str)]) -> Result<HttpResponse> {
        let mut request = self.agent.get(url);

        for (key, value) in headers {
            request = request.set(key, value);
        }

        let response = request.call().map_err(|e| match e {
            ureq::Error::Status(code, resp) => {
                let body = resp.into_string().unwrap_or_default();
                SdkError::Api {
                    code: code as i32,
                    message: body,
                }
            }
            e => SdkError::network(format!("GET请求失败: {}", e)),
        })?;

        let status = response.status();
        let body = response
            .into_string()
            .map_err(|e| SdkError::network(format!("读取响应失败: {}", e)))?
            .into_bytes();

        Ok(HttpResponse {
            status,
            headers: HashMap::new(),
            body,
        })
    }

    /// POST JSON请求便捷方法
    pub fn post_json<T: Serialize>(&self, url: &str, data: &T) -> Result<HttpResponse> {
        let request = HttpRequest::new(HttpMethod::POST, url.to_string()).with_json_body(data)?;
        self.request_sync(&request)
    }

    /// DELETE请求便捷方法
    pub fn delete(&self, url: &str) -> Result<HttpResponse> {
        let request = HttpRequest::new(HttpMethod::DELETE, url.to_string());
        self.request_sync(&request)
    }

    /// GET 获取字节数据
    pub fn get_bytes(&self, url: &str) -> Result<Vec<u8>> {
        self.get_bytes_with_headers(url, &[])
    }

    /// GET 获取字节数据（带自定义 headers）
    pub fn get_bytes_with_headers(&self, url: &str, headers: &[(&str, &str)]) -> Result<Vec<u8>> {
        let mut request = self.agent.get(url);

        for (key, value) in headers {
            request = request.set(key, value);
        }

        let response = request
            .call()
            .map_err(|e| SdkError::network(format!("GET请求失败: {}", e)))?;

        let mut body = Vec::new();
        response
            .into_reader()
            .read_to_end(&mut body)
            .map_err(|e| SdkError::network(format!("读取响应体失败: {}", e)))?;

        Ok(body)
    }

    /// POST JSON 请求（带自定义 headers）
    pub fn post_json_with_headers<T: Serialize>(
        &self,
        url: &str,
        data: &T,
        headers: &[(&str, &str)],
    ) -> Result<HttpResponse> {
        let json = serde_json::to_vec(data).map_err(|e| SdkError::Serialization(e.to_string()))?;

        let mut request = self.agent.post(url).set("Content-Type", "application/json");

        for (key, value) in headers {
            request = request.set(key, value);
        }

        let response = request.send_bytes(&json).map_err(|e| match e {
            ureq::Error::Status(code, resp) => {
                let body = resp.into_string().unwrap_or_default();
                SdkError::Api {
                    code: code as i32,
                    message: body,
                }
            }
            e => SdkError::network(format!("POST请求失败: {}", e)),
        })?;

        let status = response.status();
        let body = response
            .into_string()
            .map_err(|e| SdkError::network(format!("读取响应失败: {}", e)))?
            .into_bytes();

        Ok(HttpResponse {
            status,
            headers: HashMap::new(),
            body,
        })
    }

    /// 上传 multipart 表单数据
    pub fn upload_multipart(
        &self,
        url: &str,
        file_data: &[u8],
        filename: &str,
        fields: &[(&str, &str)],
    ) -> Result<HttpResponse> {
        self.upload_multipart_with_headers(url, file_data, filename, fields, &[])
    }

    /// 上传 multipart 表单数据（带自定义 headers）
    pub fn upload_multipart_with_headers(
        &self,
        url: &str,
        file_data: &[u8],
        filename: &str,
        fields: &[(&str, &str)],
        headers: &[(&str, &str)],
    ) -> Result<HttpResponse> {
        let boundary = format!(
            "----WebKitFormBoundary{}",
            hex::encode(&file_data[..std::cmp::min(8, file_data.len())])
        );
        let mut body = Vec::new();

        // 添加普通字段
        for (name, value) in fields {
            body.extend_from_slice(format!("--{}\r\n", boundary).as_bytes());
            body.extend_from_slice(
                format!("Content-Disposition: form-data; name=\"{}\"\r\n\r\n", name).as_bytes(),
            );
            body.extend_from_slice(value.as_bytes());
            body.extend_from_slice(b"\r\n");
        }

        // 添加文件字段
        body.extend_from_slice(format!("--{}\r\n", boundary).as_bytes());
        body.extend_from_slice(
            format!(
                "Content-Disposition: form-data; name=\"file\"; filename=\"{}\"\r\n",
                filename
            )
            .as_bytes(),
        );
        body.extend_from_slice(b"Content-Type: application/octet-stream\r\n\r\n");
        body.extend_from_slice(file_data);
        body.extend_from_slice(b"\r\n");

        // 结束边界
        body.extend_from_slice(format!("--{}--\r\n", boundary).as_bytes());

        let mut request = self.agent.post(url).set(
            "Content-Type",
            &format!("multipart/form-data; boundary={}", boundary),
        );

        // 添加自定义 headers
        for (key, value) in headers {
            request = request.set(key, value);
        }

        let response = request.send_bytes(&body).map_err(|e| match e {
            ureq::Error::Status(code, resp) => {
                let body = resp.into_string().unwrap_or_default();
                SdkError::Api {
                    code: code as i32,
                    message: body,
                }
            }
            e => SdkError::network(format!("上传失败: {}", e)),
        })?;

        let status = response.status();
        let body = response
            .into_string()
            .map_err(|e| SdkError::network(format!("读取响应失败: {}", e)))?
            .into_bytes();

        Ok(HttpResponse {
            status,
            headers: HashMap::new(),
            body,
        })
    }

    /// PUT 请求发送字节数据（用于 S3 预签名 URL 上传）
    pub fn put_bytes(&self, url: &str, data: &[u8]) -> Result<HttpResponse> {
        self.put_bytes_with_headers(url, data, &[])
    }

    /// PUT 请求发送字节数据（带自定义 headers）
    pub fn put_bytes_with_headers(
        &self,
        url: &str,
        data: &[u8],
        headers: &[(&str, &str)],
    ) -> Result<HttpResponse> {
        let mut request = self
            .agent
            .put(url)
            .set("Content-Type", "application/octet-stream");

        for (key, value) in headers {
            request = request.set(key, value);
        }

        let response = request.send_bytes(data).map_err(|e| match e {
            ureq::Error::Status(code, resp) => {
                let body_text = resp.into_string().unwrap_or_default();
                SdkError::Api {
                    code: code as i32,
                    message: body_text,
                }
            }
            e => SdkError::network(format!("PUT请求失败: {}", e)),
        })?;

        let status = response.status();
        let mut response_headers = HashMap::new();

        // 读取 ETag header（S3 返回的，用于分片上传确认）
        if let Some(etag) = response.header("etag") {
            response_headers.insert("etag".to_string(), etag.to_string());
        }

        let body = response
            .into_string()
            .map_err(|e| SdkError::network(format!("读取响应失败: {}", e)))?
            .into_bytes();

        Ok(HttpResponse {
            status,
            headers: response_headers,
            body,
        })
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl Default for SimpleHttpClient {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[async_trait]
impl HttpClient for SimpleHttpClient {
    /// Sends a native request asynchronously and returns the HTTP status, headers and raw bytes.
    async fn request(&self, request: HttpRequest) -> Result<HttpResponse> {
        let client = self
            .async_client
            .get_or_init(|| {
                let timeout = Duration::from_secs(30);
                reqwest::Client::builder()
                    .connect_timeout(timeout)
                    .read_timeout(timeout)
                    .redirect(reqwest::redirect::Policy::none())
                    .build()
                    .map_err(|error| error.without_url().to_string())
            })
            .as_ref()
            .map_err(|error| SdkError::network(error.clone()))?;
        let method = match request.method {
            HttpMethod::GET => reqwest::Method::GET,
            HttpMethod::POST => reqwest::Method::POST,
            HttpMethod::PUT => reqwest::Method::PUT,
            HttpMethod::DELETE => reqwest::Method::DELETE,
            HttpMethod::PATCH => reqwest::Method::PATCH,
        };
        let mut builder = client.request(method, request.url);
        for (name, value) in request.headers {
            builder = builder.header(name, value);
        }
        if let Some(body) = request.body {
            builder = builder.body(body);
        }
        let response = builder.send().await.map_err(async_http_error)?;
        let status = response.status().as_u16();
        tracing::debug!(
            method = request.method.as_str(),
            status,
            "native HTTP response received"
        );
        let headers = response
            .headers()
            .iter()
            .filter_map(|(name, value)| {
                Some((name.as_str().to_owned(), value.to_str().ok()?.to_owned()))
            })
            .collect();
        let body = response.bytes().await.map_err(async_http_error)?.to_vec();
        Ok(HttpResponse {
            status,
            headers,
            body,
        })
    }
}

/// Maps native transport errors without exposing request URLs or credentials.
#[cfg(not(target_arch = "wasm32"))]
fn async_http_error(error: reqwest::Error) -> SdkError {
    SdkError::network(error.without_url().to_string())
}

// ----------------------------------------------------------------------------
// WASM Implementation
// ----------------------------------------------------------------------------

/// 基于web-sys fetch的简单HTTP客户端实现（仅在WASM环境可用）
#[cfg(target_arch = "wasm32")]
#[derive(Clone)]
pub struct SimpleHttpClient;

#[cfg(target_arch = "wasm32")]
impl SimpleHttpClient {
    pub fn new() -> Self {
        Self
    }

    /// 发送异步HTTP请求
    pub async fn request_async(&self, request: &HttpRequest) -> Result<HttpResponse> {
        use wasm_bindgen::JsCast;
        use wasm_bindgen_futures::JsFuture;
        use web_sys::{Request, RequestInit, RequestMode, Response};

        let opts = RequestInit::new();
        opts.set_method(request.method.as_str());
        opts.set_mode(RequestMode::Cors);

        if let Some(body) = &request.body {
            let uint8_array = js_sys::Uint8Array::from(&body[..]);
            opts.set_body(&uint8_array);
        }

        let url = request.url.clone();
        let js_request = Request::new_with_str_and_init(&url, &opts)
            .map_err(|e| SdkError::network(format!("Build request failed: {:?}", e)))?;

        let headers_obj = js_request.headers();
        for (key, value) in &request.headers {
            headers_obj
                .set(key, value)
                .map_err(|e| SdkError::network(format!("Set header failed: {:?}", e)))?;
        }

        let window = web_sys::window()
            .ok_or_else(|| SdkError::network("Window object missing".to_string()))?;
        let resp_value = JsFuture::from(window.fetch_with_request(&js_request))
            .await
            .map_err(|e| SdkError::network(format!("Fetch failed: {:?}", e)))?;

        let resp: Response = resp_value
            .dyn_into()
            .map_err(|_| SdkError::network("Response cast failed".to_string()))?;

        let status = resp.status();

        let array_buffer = JsFuture::from(
            resp.array_buffer()
                .map_err(|e| SdkError::network(format!("ArrayBuffer failed: {:?}", e)))?,
        )
        .await
        .map_err(|e| SdkError::network(format!("Read body failed: {:?}", e)))?;

        let uint8_array = js_sys::Uint8Array::new(&array_buffer);
        let body = uint8_array.to_vec();

        let mut headers = HashMap::new();
        if let Ok(Some(ct)) = resp.headers().get("content-type") {
            headers.insert("content-type".to_string(), ct);
        }
        if let Ok(Some(etag)) = resp.headers().get("etag") {
            headers.insert("etag".to_string(), etag);
        }

        Ok(HttpResponse {
            status,
            headers,
            body,
        })
    }

    pub async fn get(&self, url: &str) -> Result<HttpResponse> {
        let request = HttpRequest::new(HttpMethod::GET, url.to_string());
        self.request_async(&request).await
    }

    pub async fn get_bytes(&self, url: &str) -> Result<Vec<u8>> {
        let response = self.get(url).await?;
        Ok(response.body)
    }

    pub async fn get_bytes_with_headers(
        &self,
        url: &str,
        headers: &[(&str, &str)],
    ) -> Result<Vec<u8>> {
        let mut request = HttpRequest::new(HttpMethod::GET, url.to_string());
        for (k, v) in headers {
            request.headers.insert(k.to_string(), v.to_string());
        }
        let response = self.request_async(&request).await?;
        Ok(response.body)
    }

    pub async fn get_with_headers(
        &self,
        url: &str,
        headers: &[(&str, &str)],
    ) -> Result<HttpResponse> {
        let mut request = HttpRequest::new(HttpMethod::GET, url.to_string());
        for (k, v) in headers {
            request.headers.insert(k.to_string(), v.to_string());
        }
        self.request_async(&request).await
    }

    pub async fn post_json_with_headers<T: Serialize>(
        &self,
        url: &str,
        data: &T,
        headers: &[(&str, &str)],
    ) -> Result<HttpResponse> {
        let mut request =
            HttpRequest::new(HttpMethod::POST, url.to_string()).with_json_body(data)?;
        for (k, v) in headers {
            request.headers.insert(k.to_string(), v.to_string());
        }
        self.request_async(&request).await
    }

    pub async fn upload_multipart_with_headers(
        &self,
        url: &str,
        file_data: &[u8],
        _filename: &str, // Filename not easily set on Blob in raw fetch without FormData, but we can do manual body construction
        fields: &[(&str, &str)],
        headers: &[(&str, &str)],
    ) -> Result<HttpResponse> {
        // Manual multipart construction
        let boundary = format!(
            "----WebKitFormBoundary{}",
            hex::encode(&file_data[..std::cmp::min(8, file_data.len())])
        );
        let mut body = Vec::new();

        // Fields
        for (name, value) in fields {
            body.extend_from_slice(format!("--{}\r\n", boundary).as_bytes());
            body.extend_from_slice(
                format!("Content-Disposition: form-data; name=\"{}\"\r\n\r\n", name).as_bytes(),
            );
            body.extend_from_slice(value.as_bytes());
            body.extend_from_slice(b"\r\n");
        }

        // File
        // Note: Filename handling in multipart manual construction
        body.extend_from_slice(format!("--{}\r\n", boundary).as_bytes());
        body.extend_from_slice(
            format!("Content-Disposition: form-data; name=\"file\"; filename=\"file.bin\"\r\n")
                .as_bytes(),
        );
        body.extend_from_slice(b"Content-Type: application/octet-stream\r\n\r\n");
        body.extend_from_slice(file_data);
        body.extend_from_slice(b"\r\n");

        body.extend_from_slice(format!("--{}--\r\n", boundary).as_bytes());

        let mut request = HttpRequest::new(HttpMethod::POST, url.to_string());
        request.body = Some(body);
        request.headers.insert(
            "Content-Type".to_string(),
            format!("multipart/form-data; boundary={}", boundary),
        );

        for (k, v) in headers {
            request.headers.insert(k.to_string(), v.to_string());
        }

        self.request_async(&request).await
    }

    pub async fn put_bytes(&self, url: &str, data: &[u8]) -> Result<HttpResponse> {
        let mut request = HttpRequest::new(HttpMethod::PUT, url.to_string());
        request.body = Some(data.to_vec());
        self.request_async(&request).await
    }

    pub async fn delete(&self, url: &str) -> Result<HttpResponse> {
        let request = HttpRequest::new(HttpMethod::DELETE, url.to_string());
        self.request_async(&request).await
    }
}

#[cfg(target_arch = "wasm32")]
#[async_trait(?Send)]
impl HttpClient for SimpleHttpClient {
    async fn request(&self, request: HttpRequest) -> Result<HttpResponse> {
        self.request_async(&request).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_http_method_as_str() {
        assert_eq!(HttpMethod::GET.as_str(), "GET");
        assert_eq!(HttpMethod::POST.as_str(), "POST");
    }

    #[test]
    fn test_http_request_builder() {
        let req = HttpRequest::new(HttpMethod::GET, "https://api.example.com".to_string())
            .with_header("X-Custom".to_string(), "value".to_string())
            .with_bearer_token("test_token");

        assert_eq!(req.method, HttpMethod::GET);
        assert_eq!(req.headers.get("X-Custom").unwrap(), "value");
        assert_eq!(
            req.headers.get("Authorization").unwrap(),
            "Bearer test_token"
        );
    }

    #[test]
    fn test_http_response_is_success() {
        let response = HttpResponse {
            status: 200,
            headers: HashMap::new(),
            body: vec![],
        };
        assert!(response.is_success());

        let response = HttpResponse {
            status: 404,
            headers: HashMap::new(),
            body: vec![],
        };
        assert!(!response.is_success());
    }

    #[derive(Serialize, Deserialize, PartialEq, Debug)]
    struct TestData {
        message: String,
    }

    #[test]
    fn test_json_serialization() {
        let data = TestData {
            message: "test".to_string(),
        };

        let req = HttpRequest::new(HttpMethod::POST, "https://api.example.com".to_string())
            .with_json_body(&data)
            .unwrap();

        assert!(req.body.is_some());
        assert_eq!(req.headers.get("Content-Type").unwrap(), "application/json");

        let response = HttpResponse {
            status: 200,
            headers: HashMap::new(),
            body: req.body.unwrap(),
        };

        let parsed: TestData = response.json().unwrap();
        assert_eq!(parsed, data);
    }
}
