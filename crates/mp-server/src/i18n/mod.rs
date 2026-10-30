#![allow(dead_code)]

//! 国际化模块
//!
//! 提供多语言支持，从 TOML 配置文件加载消息

use parking_lot::RwLock;
use serde::Deserialize;
use std::collections::HashMap;
use std::fs;
use std::path::Path;
use std::sync::Arc;

/// 默认语言
pub const DEFAULT_LOCALE: &str = "zh-CN";

/// 支持的语言列表
pub const SUPPORTED_LOCALES: &[&str] = &["zh-CN", "en-US", "ja-JP"];

/// 消息集合
#[derive(Debug, Clone, Deserialize)]
pub struct Messages {
    pub error: HashMap<String, String>,
    pub success: HashMap<String, String>,
    pub validation: HashMap<String, String>,
}

impl Messages {
    /// 获取错误消息
    pub fn get_error(&self, key: &str) -> Option<&String> {
        self.error.get(key)
    }

    /// 获取成功消息
    pub fn get_success(&self, key: &str) -> Option<&String> {
        self.success.get(key)
    }

    /// 获取验证消息
    pub fn get_validation(&self, key: &str) -> Option<&String> {
        self.validation.get(key)
    }

    /// 通用消息获取
    pub fn get(&self, category: &str, key: &str) -> Option<&String> {
        match category {
            "error" => self.get_error(key),
            "success" => self.get_success(key),
            "validation" => self.get_validation(key),
            _ => None,
        }
    }
}

/// 国际化服务
#[derive(Clone)]
pub struct I18n {
    locales: Arc<RwLock<HashMap<String, Messages>>>,
    default_locale: String,
}

impl I18n {
    /// 创建新的 I18n 实例并加载所有语言文件
    pub fn new(locales_dir: &str) -> Result<Self, I18nError> {
        let mut locales = HashMap::new();

        for locale in SUPPORTED_LOCALES {
            let file_path = format!("{}/{}.toml", locales_dir, locale);
            if Path::new(&file_path).exists() {
                let content = fs::read_to_string(&file_path)
                    .map_err(|e| I18nError::FileReadError(locale.to_string(), e.to_string()))?;

                let messages: Messages = toml::from_str(&content)
                    .map_err(|e| I18nError::ParseError(locale.to_string(), e.to_string()))?;

                locales.insert(locale.to_string(), messages);
            }
        }

        if locales.is_empty() {
            return Err(I18nError::NoLocalesLoaded);
        }

        Ok(Self {
            locales: Arc::new(RwLock::new(locales)),
            default_locale: DEFAULT_LOCALE.to_string(),
        })
    }

    /// 获取消息
    pub fn get(&self, locale: &str, category: &str, key: &str) -> String {
        let locales = self.locales.read();

        // 尝试使用指定语言
        if let Some(messages) = locales.get(locale) {
            if let Some(msg) = messages.get(category, key) {
                return msg.clone();
            }
        }

        // 回退到默认语言
        if let Some(messages) = locales.get(&self.default_locale) {
            if let Some(msg) = messages.get(category, key) {
                return msg.clone();
            }
        }

        // 返回键名作为最后回退
        format!("{}.{}", category, key)
    }

    /// 获取错误消息
    ///
    /// 接受 `ErrorCode::i18n_key()` 的完整键（`error.*` 或 `validation.*`），也接受不带表名的短键。
    pub fn error(&self, locale: &str, key: &str) -> String {
        if let Some(short) = key.strip_prefix("validation.") {
            return self.get(locale, "validation", short);
        }
        self.get(locale, "error", key.strip_prefix("error.").unwrap_or(key))
    }

    /// 获取成功消息
    pub fn success(&self, locale: &str, key: &str) -> String {
        self.get(locale, "success", key)
    }

    /// 获取验证消息
    pub fn validation(&self, locale: &str, key: &str) -> String {
        self.get(locale, "validation", key)
    }

    /// 解析 Accept-Language 头部，返回最佳匹配的语言
    pub fn parse_accept_language(header: &str) -> String {
        // 解析格式: zh-CN,zh;q=0.9,en;q=0.8
        let parts: Vec<&str> = header.split(',').collect();

        for part in parts {
            let lang = part.split(';').next().unwrap_or("").trim();

            // 精确匹配
            if SUPPORTED_LOCALES.contains(&lang) {
                return lang.to_string();
            }

            // 语言前缀匹配 (如 "zh" 匹配 "zh-CN")
            let lang_prefix = lang.split('-').next().unwrap_or("");
            for supported in SUPPORTED_LOCALES {
                if supported.starts_with(lang_prefix) {
                    return supported.to_string();
                }
            }
        }

        DEFAULT_LOCALE.to_string()
    }

    /// 检查是否支持该语言
    pub fn is_supported(locale: &str) -> bool {
        SUPPORTED_LOCALES.contains(&locale)
    }

    /// 获取所有支持的语言
    pub fn supported_locales() -> &'static [&'static str] {
        SUPPORTED_LOCALES
    }
}

static GLOBAL: std::sync::OnceLock<I18n> = std::sync::OnceLock::new();

/// 登记进程级 I18n 实例，供没有 `web::Data<I18n>` 的代码（如 `ErrorResponse::new`）本地化；只第一次生效。
pub fn set_global(i18n: I18n) {
    let _ = GLOBAL.set(i18n);
}

/// 进程级 I18n 实例（未登记时为 `None`）。
pub fn global() -> Option<&'static I18n> {
    GLOBAL.get()
}

/// I18n 错误类型
#[derive(Debug, Clone)]
pub enum I18nError {
    FileReadError(String, String),
    ParseError(String, String),
    NoLocalesLoaded,
}

impl std::fmt::Display for I18nError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            I18nError::FileReadError(locale, err) => {
                write!(f, "Failed to read locale file '{}': {}", locale, err)
            }
            I18nError::ParseError(locale, err) => {
                write!(f, "Failed to parse locale file '{}': {}", locale, err)
            }
            I18nError::NoLocalesLoaded => {
                write!(f, "No locale files were loaded")
            }
        }
    }
}

impl std::error::Error for I18nError {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_accept_language() {
        assert_eq!(I18n::parse_accept_language("zh-CN"), "zh-CN");
        assert_eq!(I18n::parse_accept_language("en-US"), "en-US");
        assert_eq!(I18n::parse_accept_language("ja-JP"), "ja-JP");
        assert_eq!(I18n::parse_accept_language("zh-CN,en;q=0.9"), "zh-CN");
        assert_eq!(I18n::parse_accept_language("en,zh;q=0.9"), "en-US");
        assert_eq!(I18n::parse_accept_language("zh"), "zh-CN");
        assert_eq!(I18n::parse_accept_language("ja"), "ja-JP");
        assert_eq!(I18n::parse_accept_language("fr"), "zh-CN"); // 不支持的语言回退到默认
    }

    #[test]
    fn test_is_supported() {
        assert!(I18n::is_supported("zh-CN"));
        assert!(I18n::is_supported("en-US"));
        assert!(I18n::is_supported("ja-JP"));
        assert!(!I18n::is_supported("fr-FR"));
        assert!(!I18n::is_supported("de-DE"));
    }

    #[test]
    fn error_accepts_full_and_short_keys() {
        let i18n = I18n::new(concat!(env!("CARGO_MANIFEST_DIR"), "/locales")).unwrap();
        let full = i18n.error("en-US", "error.auth.failed");
        assert_eq!(full, i18n.error("en-US", "auth.failed"));
        assert_ne!(full, "error.auth.failed");
        assert_eq!(
            i18n.error("en-US", "validation.username.required"),
            i18n.validation("en-US", "username.required")
        );
    }
}
