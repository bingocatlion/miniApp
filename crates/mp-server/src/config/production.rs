#![allow(dead_code)]

use serde::Deserialize;

#[derive(Deserialize)]
pub struct ProductionConfig {
    pub websocket: WebSocketConfig,
    pub database: DatabaseConfig,
    pub redis: Option<RedisConfig>, // 用于分布式部署
    pub monitoring: MonitoringConfig,
}

#[derive(Deserialize)]
pub struct WebSocketConfig {
    pub max_connections: usize,
    pub heartbeat_interval: u64,
    pub timeout: u64,
    pub message_size_limit: usize,
}

#[derive(Deserialize)]
pub struct DatabaseConfig {
    pub url: String,
}

#[derive(Deserialize)]
pub struct RedisConfig {
    pub url: String,
}

#[derive(Deserialize)]
pub struct MonitoringConfig {
    pub enabled: bool,
}

// 应用配置示例
pub fn load_production_config() -> ProductionConfig {
    config::Config::builder()
        .add_source(config::File::with_name("config/production"))
        .build()
        .unwrap()
        .try_deserialize()
        .unwrap()
}
