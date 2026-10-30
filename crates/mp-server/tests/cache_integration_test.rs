//! Redis 缓存集成测试
//!
//! 使用真实 Redis 服务器进行测试
//!
//! 运行测试:
//! ```bash
//! cargo test --features redis-cache --test cache_integration_test -- --nocapture
//! ```

#[cfg(feature = "redis-cache")]
mod tests {
    // 测试服务器配置
    mod server_config {
        /// 单节点 Redis 配置
        pub fn standalone_host() -> String {
            std::env::var("REDIS_HOST").unwrap_or_else(|_| "127.0.0.1".to_string())
        }
        pub fn standalone_port() -> u16 {
            std::env::var("REDIS_PORT")
                .unwrap_or_else(|_| "6379".to_string())
                .parse()
                .unwrap()
        }
        pub fn standalone_password() -> String {
            std::env::var("REDIS_PASSWORD").unwrap_or_else(|_| "".to_string())
        }

        /// 哨兵模式配置
        pub const SENTINEL_NODES: &[&str] = &["redis://127.0.0.1:26379"];
        pub const SENTINEL_MASTER_NAME: &str = "mymaster";

        /// 集群模式配置
        pub const CLUSTER_NODES: &[&str] = &["redis://127.0.0.1:7001"];

        /// 获取单节点 Redis URL
        pub fn standalone_url() -> String {
            let pass = standalone_password();
            if pass.is_empty() {
                format!("redis://{}:{}", standalone_host(), standalone_port())
            } else {
                format!(
                    "redis://:{}@{}:{}",
                    pass,
                    standalone_host(),
                    standalone_port()
                )
            }
        }

        /// 获取哨兵节点列表
        pub fn sentinel_nodes() -> Vec<String> {
            SENTINEL_NODES.iter().map(|s| s.to_string()).collect()
        }

        /// 获取集群节点列表
        pub fn cluster_nodes() -> Vec<String> {
            CLUSTER_NODES.iter().map(|s| s.to_string()).collect()
        }
    }

    use server_config::*;

    // ========================================
    // 单节点模式测试
    // ========================================

    mod standalone_tests {
        use super::*;

        #[tokio::test]
        async fn test_standalone_connection() {
            use mp_server::cache::{RedisConfig, UnifiedRedisClient};

            let mut config = RedisConfig::standalone(standalone_url());
            let pass = standalone_password();
            if !pass.is_empty() {
                config.password = Some(pass);
            }

            match UnifiedRedisClient::new(config).await {
                Ok(client) => {
                    println!("✅ 单节点 Redis 连接成功");
                    assert!(client.is_healthy().await);
                    println!("✅ 健康检查通过");
                }
                Err(e) => {
                    println!("❌ 单节点 Redis 连接失败: {:?}", e);
                    // 如果服务器不可用，跳过测试而不是失败
                    println!("⚠️ 跳过测试 - 服务器可能不可用");
                }
            }
        }

        #[tokio::test]
        async fn test_standalone_set_get() {
            use mp_server::cache::{CommandBuilder, RedisConfig, UnifiedRedisClient};

            let mut config = RedisConfig::standalone(standalone_url());
            if !standalone_password().is_empty() {
                config.password = Some(standalone_password());
            }

            let client = match UnifiedRedisClient::new(config).await {
                Ok(c) => c,
                Err(e) => {
                    println!("⚠️ 跳过测试 - 连接失败: {:?}", e);
                    return;
                }
            };

            let mut conn = client.get_connection().await.unwrap();

            // 测试 SET
            let test_key = "test:standalone:key1";
            let test_value = "hello_standalone";

            let cmd = CommandBuilder::set(test_key, test_value).ex(60).build();
            let result = conn.execute(&cmd).await;
            assert!(result.is_ok(), "SET 命令应该成功");
            println!("✅ SET {} = {}", test_key, test_value);

            // 测试 GET
            let cmd = CommandBuilder::get(test_key).build();
            let value: String = conn.execute_typed(&cmd).await.unwrap();
            assert_eq!(value, test_value);
            println!("✅ GET {} = {}", test_key, value);

            // 清理
            let cmd = CommandBuilder::del(&[test_key]).build();
            conn.execute(&cmd).await.unwrap();
            println!("✅ DEL {}", test_key);
        }

        #[tokio::test]
        async fn test_standalone_hash_operations() {
            use mp_server::cache::{CommandBuilder, RedisConfig, UnifiedRedisClient};

            let mut config = RedisConfig::standalone(standalone_url());
            if !standalone_password().is_empty() {
                config.password = Some(standalone_password());
            }

            let client = match UnifiedRedisClient::new(config).await {
                Ok(c) => c,
                Err(e) => {
                    println!("⚠️ 跳过测试 - 连接失败: {:?}", e);
                    return;
                }
            };

            let mut conn = client.get_connection().await.unwrap();

            let hash_key = "test:standalone:user:1";

            // HSET
            let cmd = CommandBuilder::hset(hash_key, "name", "张三").build();
            conn.execute(&cmd).await.unwrap();
            println!("✅ HSET {} name = 张三", hash_key);

            let cmd = CommandBuilder::hset(hash_key, "age", "30").build();
            conn.execute(&cmd).await.unwrap();
            println!("✅ HSET {} age = 30", hash_key);

            // HGET
            let cmd = CommandBuilder::hget(hash_key, "name").build();
            let name: String = conn.execute_typed(&cmd).await.unwrap();
            assert_eq!(name, "张三");
            println!("✅ HGET {} name = {}", hash_key, name);

            // HGETALL
            let cmd = CommandBuilder::hgetall(hash_key).build();
            let result = conn.execute(&cmd).await.unwrap();
            println!("✅ HGETALL {}: {:?}", hash_key, result);

            // 清理
            let cmd = CommandBuilder::del(&[hash_key]).build();
            conn.execute(&cmd).await.unwrap();
            println!("✅ DEL {}", hash_key);
        }

        #[tokio::test]
        async fn test_standalone_list_operations() {
            use mp_server::cache::{CommandBuilder, RedisConfig, UnifiedRedisClient};

            let mut config = RedisConfig::standalone(standalone_url());
            if !standalone_password().is_empty() {
                config.password = Some(standalone_password());
            }

            let client = match UnifiedRedisClient::new(config).await {
                Ok(c) => c,
                Err(e) => {
                    println!("⚠️ 跳过测试 - 连接失败: {:?}", e);
                    return;
                }
            };

            let mut conn = client.get_connection().await.unwrap();

            let list_key = "test:standalone:list1";

            // 清理旧数据
            let cmd = CommandBuilder::del(&[list_key]).build();
            conn.execute(&cmd).await.ok();

            // LPUSH
            let cmd = CommandBuilder::lpush(list_key, &["item1", "item2", "item3"]).build();
            conn.execute(&cmd).await.unwrap();
            println!("✅ LPUSH {} item1, item2, item3", list_key);

            // LRANGE
            let cmd = CommandBuilder::lrange(list_key, 0, -1).build();
            let result = conn.execute(&cmd).await.unwrap();
            println!("✅ LRANGE {} 0 -1: {:?}", list_key, result);

            // LLEN
            let cmd = CommandBuilder::llen(list_key).build();
            let len: i64 = conn.execute_typed(&cmd).await.unwrap();
            assert_eq!(len, 3);
            println!("✅ LLEN {} = {}", list_key, len);

            // 清理
            let cmd = CommandBuilder::del(&[list_key]).build();
            conn.execute(&cmd).await.unwrap();
            println!("✅ DEL {}", list_key);
        }

        #[tokio::test]
        async fn test_standalone_pipeline() {
            use mp_server::cache::{CommandBuilder, RedisConfig, UnifiedRedisClient};

            let mut config = RedisConfig::standalone(standalone_url());
            if !standalone_password().is_empty() {
                config.password = Some(standalone_password());
            }

            let client = match UnifiedRedisClient::new(config).await {
                Ok(c) => c,
                Err(e) => {
                    println!("⚠️ 跳过测试 - 连接失败: {:?}", e);
                    return;
                }
            };

            let mut conn = client.get_connection().await.unwrap();

            // 使用管道批量设置
            let pipeline = CommandBuilder::pipeline()
                .set("test:pipeline:k1", "v1")
                .set("test:pipeline:k2", "v2")
                .set("test:pipeline:k3", "v3")
                .incr("test:pipeline:counter")
                .build();

            let results = conn.execute_pipeline(&pipeline).await.unwrap();
            println!("✅ 管道执行成功，结果数量: {}", results.len());

            // 验证
            let cmd = CommandBuilder::get("test:pipeline:k1").build();
            let v1: String = conn.execute_typed(&cmd).await.unwrap();
            assert_eq!(v1, "v1");
            println!("✅ 验证 test:pipeline:k1 = {}", v1);

            // 清理
            let pipeline = CommandBuilder::pipeline()
                .del("test:pipeline:k1")
                .del("test:pipeline:k2")
                .del("test:pipeline:k3")
                .del("test:pipeline:counter")
                .build();
            conn.execute_pipeline(&pipeline).await.unwrap();
            println!("✅ 清理完成");
        }

        #[tokio::test]
        async fn test_standalone_incr_decr() {
            use mp_server::cache::{CommandBuilder, RedisConfig, UnifiedRedisClient};

            let mut config = RedisConfig::standalone(standalone_url());
            if !standalone_password().is_empty() {
                config.password = Some(standalone_password());
            }

            let client = match UnifiedRedisClient::new(config).await {
                Ok(c) => c,
                Err(e) => {
                    println!("⚠️ 跳过测试 - 连接失败: {:?}", e);
                    return;
                }
            };

            let mut conn = client.get_connection().await.unwrap();

            let counter_key = "test:standalone:counter";

            // 清理
            let cmd = CommandBuilder::del(&[counter_key]).build();
            conn.execute(&cmd).await.ok();

            // INCR
            let cmd = CommandBuilder::incr(counter_key).build();
            let val: i64 = conn.execute_typed(&cmd).await.unwrap();
            assert_eq!(val, 1);
            println!("✅ INCR {} = {}", counter_key, val);

            // INCRBY
            let cmd = CommandBuilder::incrby(counter_key, 10).build();
            let val: i64 = conn.execute_typed(&cmd).await.unwrap();
            assert_eq!(val, 11);
            println!("✅ INCRBY {} 10 = {}", counter_key, val);

            // DECR
            let cmd = CommandBuilder::decr(counter_key).build();
            let val: i64 = conn.execute_typed(&cmd).await.unwrap();
            assert_eq!(val, 10);
            println!("✅ DECR {} = {}", counter_key, val);

            // 清理
            let cmd = CommandBuilder::del(&[counter_key]).build();
            conn.execute(&cmd).await.unwrap();
        }

        #[tokio::test]
        async fn test_standalone_expire_ttl() {
            use mp_server::cache::{CommandBuilder, RedisConfig, UnifiedRedisClient};

            let mut config = RedisConfig::standalone(standalone_url());
            if !standalone_password().is_empty() {
                config.password = Some(standalone_password());
            }

            let client = match UnifiedRedisClient::new(config).await {
                Ok(c) => c,
                Err(e) => {
                    println!("⚠️ 跳过测试 - 连接失败: {:?}", e);
                    return;
                }
            };

            let mut conn = client.get_connection().await.unwrap();

            let key = "test:standalone:expire_test";

            // SET with EX
            let cmd = CommandBuilder::set(key, "expiring_value").ex(300).build();
            conn.execute(&cmd).await.unwrap();
            println!("✅ SET {} with 300s expiration", key);

            // TTL
            let cmd = CommandBuilder::ttl(key).build();
            let ttl: i64 = conn.execute_typed(&cmd).await.unwrap();
            assert!(ttl > 0 && ttl <= 300);
            println!("✅ TTL {} = {}s", key, ttl);

            // EXPIRE (修改过期时间)
            let cmd = CommandBuilder::expire(key, 60).build();
            conn.execute(&cmd).await.unwrap();
            println!("✅ EXPIRE {} 60", key);

            // 再次检查 TTL
            let cmd = CommandBuilder::ttl(key).build();
            let ttl: i64 = conn.execute_typed(&cmd).await.unwrap();
            assert!(ttl > 0 && ttl <= 60);
            println!("✅ TTL {} = {}s (after EXPIRE)", key, ttl);

            // 清理
            let cmd = CommandBuilder::del(&[key]).build();
            conn.execute(&cmd).await.unwrap();
        }

        #[tokio::test]
        async fn test_standalone_set_operations() {
            use mp_server::cache::{CommandBuilder, RedisConfig, UnifiedRedisClient};

            let mut config = RedisConfig::standalone(standalone_url());
            if !standalone_password().is_empty() {
                config.password = Some(standalone_password());
            }

            let client = match UnifiedRedisClient::new(config).await {
                Ok(c) => c,
                Err(e) => {
                    println!("⚠️ 跳过测试 - 连接失败: {:?}", e);
                    return;
                }
            };

            let mut conn = client.get_connection().await.unwrap();

            let set_key = "test:standalone:set1";

            // 清理
            let cmd = CommandBuilder::del(&[set_key]).build();
            conn.execute(&cmd).await.ok();

            // SADD
            let cmd = CommandBuilder::sadd(set_key, &["member1", "member2", "member3"]).build();
            conn.execute(&cmd).await.unwrap();
            println!("✅ SADD {} member1, member2, member3", set_key);

            // SCARD
            let cmd = CommandBuilder::scard(set_key).build();
            let count: i64 = conn.execute_typed(&cmd).await.unwrap();
            assert_eq!(count, 3);
            println!("✅ SCARD {} = {}", set_key, count);

            // SISMEMBER
            let cmd = CommandBuilder::sismember(set_key, "member1").build();
            let exists: i64 = conn.execute_typed(&cmd).await.unwrap();
            assert_eq!(exists, 1);
            println!("✅ SISMEMBER {} member1 = {}", set_key, exists);

            // SMEMBERS
            let cmd = CommandBuilder::smembers(set_key).build();
            let result = conn.execute(&cmd).await.unwrap();
            println!("✅ SMEMBERS {}: {:?}", set_key, result);

            // 清理
            let cmd = CommandBuilder::del(&[set_key]).build();
            conn.execute(&cmd).await.unwrap();
        }

        #[tokio::test]
        async fn test_standalone_sorted_set_operations() {
            use mp_server::cache::{CommandBuilder, RedisConfig, UnifiedRedisClient};

            let mut config = RedisConfig::standalone(standalone_url());
            if !standalone_password().is_empty() {
                config.password = Some(standalone_password());
            }

            let client = match UnifiedRedisClient::new(config).await {
                Ok(c) => c,
                Err(e) => {
                    println!("⚠️ 跳过测试 - 连接失败: {:?}", e);
                    return;
                }
            };

            let mut conn = client.get_connection().await.unwrap();

            let zset_key = "test:standalone:leaderboard";

            // 清理
            let cmd = CommandBuilder::del(&[zset_key]).build();
            conn.execute(&cmd).await.ok();

            // ZADD
            let cmd = CommandBuilder::zadd(
                zset_key,
                &[(100.0, "player1"), (200.0, "player2"), (150.0, "player3")],
            )
            .build();
            conn.execute(&cmd).await.unwrap();
            println!("✅ ZADD {} 多个成员", zset_key);

            // ZCARD
            let cmd = CommandBuilder::zcard(zset_key).build();
            let count: i64 = conn.execute_typed(&cmd).await.unwrap();
            assert_eq!(count, 3);
            println!("✅ ZCARD {} = {}", zset_key, count);

            // ZRANGE (升序)
            let cmd = CommandBuilder::zrange(zset_key, 0, -1, true).build();
            let result = conn.execute(&cmd).await.unwrap();
            println!("✅ ZRANGE {} 0 -1 WITHSCORES: {:?}", zset_key, result);

            // ZREVRANGE (降序)
            let cmd = CommandBuilder::zrevrange(zset_key, 0, 0, true).build();
            let result = conn.execute(&cmd).await.unwrap();
            println!("✅ ZREVRANGE {} 0 0 (第一名): {:?}", zset_key, result);

            // ZSCORE
            let cmd = CommandBuilder::zscore(zset_key, "player2").build();
            let score: f64 = conn.execute_typed(&cmd).await.unwrap();
            assert_eq!(score, 200.0);
            println!("✅ ZSCORE {} player2 = {}", zset_key, score);

            // 清理
            let cmd = CommandBuilder::del(&[zset_key]).build();
            conn.execute(&cmd).await.unwrap();
        }

        #[tokio::test]
        async fn test_standalone_metrics() {
            use mp_server::cache::{CommandBuilder, RedisConfig, UnifiedRedisClient};

            let mut config = RedisConfig::standalone(standalone_url());
            if !standalone_password().is_empty() {
                config.password = Some(standalone_password());
            }

            let client = match UnifiedRedisClient::new(config).await {
                Ok(c) => c,
                Err(e) => {
                    println!("⚠️ 跳过测试 - 连接失败: {:?}", e);
                    return;
                }
            };

            // 执行一些命令
            let mut conn = client.get_connection().await.unwrap();
            for i in 0..5 {
                let cmd = CommandBuilder::set(format!("test:metrics:{}", i), "value").build();
                conn.execute(&cmd).await.unwrap();
            }

            // 检查指标
            let metrics = client.metrics();
            println!(
                "✅ 连接成功次数: {}",
                metrics
                    .connection_successes
                    .load(std::sync::atomic::Ordering::Relaxed)
            );
            println!("✅ 运行时间: {:?}", metrics.uptime());

            // 导出 JSON
            let json = metrics.to_json().await;
            println!(
                "✅ 指标 JSON: {}",
                serde_json::to_string_pretty(&json).unwrap()
            );

            // 清理
            for i in 0..5 {
                let cmd = CommandBuilder::del(&[&format!("test:metrics:{}", i)]).build();
                conn.execute(&cmd).await.ok();
            }
        }
    }

    // ========================================
    // 哨兵模式测试
    // ========================================

    mod sentinel_tests {
        use super::*;

        #[tokio::test]
        async fn test_sentinel_connection() {
            use mp_server::cache::{RedisConfig, RedisMode, SentinelConfig, UnifiedRedisClient};

            // 哨兵 master 不需要密码
            let mut config = RedisConfig::default();
            config.enabled = true;
            config.mode = RedisMode::Sentinel(SentinelConfig {
                master_name: SENTINEL_MASTER_NAME.to_string(),
                sentinel_nodes: sentinel_nodes(),
                read_from_replicas: false,
            });

            match UnifiedRedisClient::new(config).await {
                Ok(client) => {
                    println!("✅ 哨兵模式 Redis 连接成功");
                    assert_eq!(client.mode_name(), "sentinel");

                    if client.is_healthy().await {
                        println!("✅ 健康检查通过");
                    } else {
                        println!("⚠️ 健康检查未通过");
                    }
                }
                Err(e) => {
                    println!("❌ 哨兵模式连接失败: {:?}", e);
                    println!("⚠️ 跳过测试 - 哨兵服务器可能不可用");
                }
            }
        }

        #[tokio::test]
        async fn test_sentinel_basic_operations() {
            use mp_server::cache::{
                CommandBuilder, RedisConfig, RedisMode, SentinelConfig, UnifiedRedisClient,
            };

            // 哨兵 master 不需要密码
            let mut config = RedisConfig::default();
            config.enabled = true;
            config.mode = RedisMode::Sentinel(SentinelConfig {
                master_name: SENTINEL_MASTER_NAME.to_string(),
                sentinel_nodes: sentinel_nodes(),
                read_from_replicas: false,
            });

            let client = match UnifiedRedisClient::new(config).await {
                Ok(c) => c,
                Err(e) => {
                    println!("⚠️ 跳过测试 - 哨兵连接失败: {:?}", e);
                    return;
                }
            };

            let mut conn = client.get_connection().await.unwrap();

            // SET/GET 测试
            let key = "test:sentinel:key1";
            let cmd = CommandBuilder::set(key, "sentinel_value").ex(60).build();
            conn.execute(&cmd).await.unwrap();
            println!("✅ [Sentinel] SET {}", key);

            let cmd = CommandBuilder::get(key).build();
            let value: String = conn.execute_typed(&cmd).await.unwrap();
            assert_eq!(value, "sentinel_value");
            println!("✅ [Sentinel] GET {} = {}", key, value);

            // 清理
            let cmd = CommandBuilder::del(&[key]).build();
            conn.execute(&cmd).await.unwrap();
            println!("✅ [Sentinel] DEL {}", key);
        }

        #[tokio::test]
        async fn test_sentinel_hash_operations() {
            use mp_server::cache::{
                CommandBuilder, RedisConfig, RedisMode, SentinelConfig, UnifiedRedisClient,
            };

            // 哨兵 master 不需要密码
            let mut config = RedisConfig::default();
            config.enabled = true;
            config.mode = RedisMode::Sentinel(SentinelConfig {
                master_name: SENTINEL_MASTER_NAME.to_string(),
                sentinel_nodes: sentinel_nodes(),
                read_from_replicas: false,
            });

            let client = match UnifiedRedisClient::new(config).await {
                Ok(c) => c,
                Err(e) => {
                    println!("⚠️ 跳过测试 - 哨兵连接失败: {:?}", e);
                    return;
                }
            };

            let mut conn = client.get_connection().await.unwrap();

            let hash_key = "sentinel:user:info";

            // HSET
            let cmd = CommandBuilder::hset(hash_key, "name", "sentinel_user").build();
            conn.execute(&cmd).await.unwrap();
            println!("✅ [Sentinel] HSET {} name", hash_key);

            let cmd = CommandBuilder::hset(hash_key, "role", "admin").build();
            conn.execute(&cmd).await.unwrap();
            println!("✅ [Sentinel] HSET {} role", hash_key);

            // HGETALL
            let cmd = CommandBuilder::hgetall(hash_key).build();
            let result = conn.execute(&cmd).await.unwrap();
            println!("✅ [Sentinel] HGETALL {}: {:?}", hash_key, result);

            // 清理
            let cmd = CommandBuilder::del(&[hash_key]).build();
            conn.execute(&cmd).await.unwrap();
            println!("✅ [Sentinel] 哈希测试完成");
        }

        #[tokio::test]
        async fn test_sentinel_list_operations() {
            use mp_server::cache::{
                CommandBuilder, RedisConfig, RedisMode, SentinelConfig, UnifiedRedisClient,
            };

            // 哨兵 master 不需要密码
            let mut config = RedisConfig::default();
            config.enabled = true;
            config.mode = RedisMode::Sentinel(SentinelConfig {
                master_name: SENTINEL_MASTER_NAME.to_string(),
                sentinel_nodes: sentinel_nodes(),
                read_from_replicas: false,
            });

            let client = match UnifiedRedisClient::new(config).await {
                Ok(c) => c,
                Err(e) => {
                    println!("⚠️ 跳过测试 - 哨兵连接失败: {:?}", e);
                    return;
                }
            };

            let mut conn = client.get_connection().await.unwrap();

            let list_key = "sentinel:task:queue";

            // 清理
            let cmd = CommandBuilder::del(&[list_key]).build();
            conn.execute(&cmd).await.ok();

            // RPUSH
            let cmd = CommandBuilder::rpush(list_key, &["task1", "task2", "task3"]).build();
            conn.execute(&cmd).await.unwrap();
            println!("✅ [Sentinel] RPUSH {} 3 items", list_key);

            // LLEN
            let cmd = CommandBuilder::llen(list_key).build();
            let len: i64 = conn.execute_typed(&cmd).await.unwrap();
            assert_eq!(len, 3);
            println!("✅ [Sentinel] LLEN {} = {}", list_key, len);

            // LRANGE
            let cmd = CommandBuilder::lrange(list_key, 0, -1).build();
            let result = conn.execute(&cmd).await.unwrap();
            println!("✅ [Sentinel] LRANGE {}: {:?}", list_key, result);

            // LPOP
            let cmd = CommandBuilder::lpop(list_key).build();
            let item: String = conn.execute_typed(&cmd).await.unwrap();
            assert_eq!(item, "task1");
            println!("✅ [Sentinel] LPOP {} = {}", list_key, item);

            // 清理
            let cmd = CommandBuilder::del(&[list_key]).build();
            conn.execute(&cmd).await.unwrap();
            println!("✅ [Sentinel] 列表测试完成");
        }

        #[tokio::test]
        async fn test_sentinel_counter() {
            use mp_server::cache::{
                CommandBuilder, RedisConfig, RedisMode, SentinelConfig, UnifiedRedisClient,
            };

            // 哨兵 master 不需要密码
            let mut config = RedisConfig::default();
            config.enabled = true;
            config.mode = RedisMode::Sentinel(SentinelConfig {
                master_name: SENTINEL_MASTER_NAME.to_string(),
                sentinel_nodes: sentinel_nodes(),
                read_from_replicas: false,
            });

            let client = match UnifiedRedisClient::new(config).await {
                Ok(c) => c,
                Err(e) => {
                    println!("⚠️ 跳过测试 - 哨兵连接失败: {:?}", e);
                    return;
                }
            };

            let mut conn = client.get_connection().await.unwrap();

            let counter_key = "sentinel:page:views";

            // 清理
            let cmd = CommandBuilder::del(&[counter_key]).build();
            conn.execute(&cmd).await.ok();

            // INCR
            for i in 1..=5 {
                let cmd = CommandBuilder::incr(counter_key).build();
                let val: i64 = conn.execute_typed(&cmd).await.unwrap();
                assert_eq!(val, i);
            }
            println!("✅ [Sentinel] INCR {} 5 times = 5", counter_key);

            // INCRBY
            let cmd = CommandBuilder::incrby(counter_key, 95).build();
            let val: i64 = conn.execute_typed(&cmd).await.unwrap();
            assert_eq!(val, 100);
            println!("✅ [Sentinel] INCRBY {} 95 = {}", counter_key, val);

            // 清理
            let cmd = CommandBuilder::del(&[counter_key]).build();
            conn.execute(&cmd).await.unwrap();
            println!("✅ [Sentinel] 计数器测试完成");
        }

        #[tokio::test]
        async fn test_sentinel_expire() {
            use mp_server::cache::{
                CommandBuilder, RedisConfig, RedisMode, SentinelConfig, UnifiedRedisClient,
            };

            // 哨兵 master 不需要密码
            let mut config = RedisConfig::default();
            config.enabled = true;
            config.mode = RedisMode::Sentinel(SentinelConfig {
                master_name: SENTINEL_MASTER_NAME.to_string(),
                sentinel_nodes: sentinel_nodes(),
                read_from_replicas: false,
            });

            let client = match UnifiedRedisClient::new(config).await {
                Ok(c) => c,
                Err(e) => {
                    println!("⚠️ 跳过测试 - 哨兵连接失败: {:?}", e);
                    return;
                }
            };

            let mut conn = client.get_connection().await.unwrap();

            let key = "sentinel:session:token";

            // SET with EX
            let cmd = CommandBuilder::set(key, "session_data").ex(120).build();
            conn.execute(&cmd).await.unwrap();
            println!("✅ [Sentinel] SET {} with 120s TTL", key);

            // TTL
            let cmd = CommandBuilder::ttl(key).build();
            let ttl: i64 = conn.execute_typed(&cmd).await.unwrap();
            assert!(ttl > 0 && ttl <= 120);
            println!("✅ [Sentinel] TTL {} = {}s", key, ttl);

            // EXISTS
            let cmd = CommandBuilder::exists(&[key]).build();
            let exists: i64 = conn.execute_typed(&cmd).await.unwrap();
            assert_eq!(exists, 1);
            println!("✅ [Sentinel] EXISTS {} = {}", key, exists);

            // 清理
            let cmd = CommandBuilder::del(&[key]).build();
            conn.execute(&cmd).await.unwrap();
            println!("✅ [Sentinel] 过期测试完成");
        }
    }

    // ========================================
    // 集群模式测试
    // ========================================

    mod cluster_tests {
        use super::*;

        #[tokio::test]
        async fn test_cluster_connection() {
            use mp_server::cache::{RedisConfig, UnifiedRedisClient};

            // 集群节点不需要密码
            let config = RedisConfig::cluster(cluster_nodes());

            match UnifiedRedisClient::new(config).await {
                Ok(client) => {
                    println!("✅ 集群模式 Redis 连接成功");
                    assert_eq!(client.mode_name(), "cluster");

                    if client.is_healthy().await {
                        println!("✅ 健康检查通过");
                    } else {
                        println!("⚠️ 健康检查未通过");
                    }
                }
                Err(e) => {
                    println!("❌ 集群模式连接失败: {:?}", e);
                    println!("⚠️ 跳过测试 - 集群服务器可能不可用");
                }
            }
        }

        #[tokio::test]
        async fn test_cluster_basic_operations() {
            use mp_server::cache::{CommandBuilder, RedisConfig, UnifiedRedisClient};

            // 集群节点不需要密码
            let config = RedisConfig::cluster(cluster_nodes());

            let client = match UnifiedRedisClient::new(config).await {
                Ok(c) => c,
                Err(e) => {
                    println!("⚠️ 跳过测试 - 集群连接失败: {:?}", e);
                    return;
                }
            };

            let mut conn = client.get_connection().await.unwrap();

            // SET/GET 测试 (使用相同的 hash tag 确保在同一个槽)
            let key = "test:{cluster}:key1";
            let cmd = CommandBuilder::set(key, "cluster_value").ex(60).build();
            conn.execute(&cmd).await.unwrap();
            println!("✅ [Cluster] SET {}", key);

            let cmd = CommandBuilder::get(key).build();
            let value: String = conn.execute_typed(&cmd).await.unwrap();
            assert_eq!(value, "cluster_value");
            println!("✅ [Cluster] GET {} = {}", key, value);

            // 清理
            let cmd = CommandBuilder::del(&[key]).build();
            conn.execute(&cmd).await.unwrap();
            println!("✅ [Cluster] DEL {}", key);
        }

        #[tokio::test]
        async fn test_cluster_hash_tag() {
            use mp_server::cache::{CommandBuilder, RedisConfig, UnifiedRedisClient};

            // 集群节点不需要密码
            let config = RedisConfig::cluster(cluster_nodes());

            let client = match UnifiedRedisClient::new(config).await {
                Ok(c) => c,
                Err(e) => {
                    println!("⚠️ 跳过测试 - 集群连接失败: {:?}", e);
                    return;
                }
            };

            let mut conn = client.get_connection().await.unwrap();

            // 使用 hash tag 确保多个 key 在同一个槽
            let keys = vec![
                "user:{12345}:name",
                "user:{12345}:email",
                "user:{12345}:age",
            ];

            // 设置值
            for key in &keys {
                let cmd = CommandBuilder::set(*key, format!("value_of_{}", key))
                    .ex(60)
                    .build();
                conn.execute(&cmd).await.unwrap();
                println!("✅ [Cluster] SET {}", key);
            }

            // 获取值
            for key in &keys {
                let cmd = CommandBuilder::get(*key).build();
                let value: String = conn.execute_typed(&cmd).await.unwrap();
                println!("✅ [Cluster] GET {} = {}", key, value);
            }

            // 清理
            for key in &keys {
                let cmd = CommandBuilder::del(&[*key]).build();
                conn.execute(&cmd).await.ok();
            }
            println!("✅ [Cluster] 清理完成");
        }

        #[tokio::test]
        async fn test_cluster_multi_slot_operations() {
            use mp_server::cache::{CommandBuilder, RedisConfig, UnifiedRedisClient};

            // 集群节点不需要密码
            let config = RedisConfig::cluster(cluster_nodes());

            let client = match UnifiedRedisClient::new(config).await {
                Ok(c) => c,
                Err(e) => {
                    println!("⚠️ 跳过测试 - 集群连接失败: {:?}", e);
                    return;
                }
            };

            let mut conn = client.get_connection().await.unwrap();

            // 测试跨槽的操作（不同的 key 会分布到不同的槽）
            let keys = vec![
                "cluster:slot1:key",
                "cluster:slot2:key",
                "cluster:slot3:key",
            ];

            // 单独设置每个 key
            for (i, key) in keys.iter().enumerate() {
                let cmd = CommandBuilder::set(*key, format!("value_{}", i))
                    .ex(60)
                    .build();
                conn.execute(&cmd).await.unwrap();
                println!("✅ [Cluster] SET {} = value_{}", key, i);
            }

            // 单独获取每个 key
            for (i, key) in keys.iter().enumerate() {
                let cmd = CommandBuilder::get(*key).build();
                let value: String = conn.execute_typed(&cmd).await.unwrap();
                assert_eq!(value, format!("value_{}", i));
                println!("✅ [Cluster] GET {} = {}", key, value);
            }

            // 清理
            for key in &keys {
                let cmd = CommandBuilder::del(&[*key]).build();
                conn.execute(&cmd).await.ok();
            }
            println!("✅ [Cluster] 跨槽操作测试完成");
        }

        #[tokio::test]
        async fn test_cluster_hash_operations() {
            use mp_server::cache::{CommandBuilder, RedisConfig, UnifiedRedisClient};

            // 集群节点不需要密码
            let config = RedisConfig::cluster(cluster_nodes());

            let client = match UnifiedRedisClient::new(config).await {
                Ok(c) => c,
                Err(e) => {
                    println!("⚠️ 跳过测试 - 集群连接失败: {:?}", e);
                    return;
                }
            };

            let mut conn = client.get_connection().await.unwrap();

            let hash_key = "cluster:user:profile";

            // HSET 多个字段
            let cmd = CommandBuilder::hset(hash_key, "username", "cluster_user").build();
            conn.execute(&cmd).await.unwrap();
            println!("✅ [Cluster] HSET {} username", hash_key);

            let cmd = CommandBuilder::hset(hash_key, "email", "user@cluster.com").build();
            conn.execute(&cmd).await.unwrap();
            println!("✅ [Cluster] HSET {} email", hash_key);

            let cmd = CommandBuilder::hset(hash_key, "age", "25").build();
            conn.execute(&cmd).await.unwrap();
            println!("✅ [Cluster] HSET {} age", hash_key);

            // HGETALL
            let cmd = CommandBuilder::hgetall(hash_key).build();
            let result = conn.execute(&cmd).await.unwrap();
            println!("✅ [Cluster] HGETALL {}: {:?}", hash_key, result);

            // HGET
            let cmd = CommandBuilder::hget(hash_key, "username").build();
            let username: String = conn.execute_typed(&cmd).await.unwrap();
            assert_eq!(username, "cluster_user");
            println!("✅ [Cluster] HGET {} username = {}", hash_key, username);

            // 清理
            let cmd = CommandBuilder::del(&[hash_key]).build();
            conn.execute(&cmd).await.unwrap();
            println!("✅ [Cluster] 哈希操作测试完成");
        }

        #[tokio::test]
        async fn test_cluster_sorted_set() {
            use mp_server::cache::{CommandBuilder, RedisConfig, UnifiedRedisClient};

            // 集群节点不需要密码
            let config = RedisConfig::cluster(cluster_nodes());

            let client = match UnifiedRedisClient::new(config).await {
                Ok(c) => c,
                Err(e) => {
                    println!("⚠️ 跳过测试 - 集群连接失败: {:?}", e);
                    return;
                }
            };

            let mut conn = client.get_connection().await.unwrap();

            let zset_key = "cluster:game:leaderboard";

            // ZADD 添加玩家分数
            let cmd = CommandBuilder::zadd(
                zset_key,
                &[
                    (1000.0, "player_alpha"),
                    (2500.0, "player_beta"),
                    (1800.0, "player_gamma"),
                    (3200.0, "player_delta"),
                ],
            )
            .build();
            conn.execute(&cmd).await.unwrap();
            println!("✅ [Cluster] ZADD {} 4 players", zset_key);

            // ZCARD
            let cmd = CommandBuilder::zcard(zset_key).build();
            let count: i64 = conn.execute_typed(&cmd).await.unwrap();
            assert_eq!(count, 4);
            println!("✅ [Cluster] ZCARD {} = {}", zset_key, count);

            // ZREVRANGE (获取前3名)
            let cmd = CommandBuilder::zrevrange(zset_key, 0, 2, true).build();
            let result = conn.execute(&cmd).await.unwrap();
            println!("✅ [Cluster] Top 3 players: {:?}", result);

            // ZSCORE
            let cmd = CommandBuilder::zscore(zset_key, "player_delta").build();
            let score: f64 = conn.execute_typed(&cmd).await.unwrap();
            assert_eq!(score, 3200.0);
            println!("✅ [Cluster] ZSCORE player_delta = {}", score);

            // 清理
            let cmd = CommandBuilder::del(&[zset_key]).build();
            conn.execute(&cmd).await.unwrap();
            println!("✅ [Cluster] 有序集合测试完成");
        }

        #[tokio::test]
        async fn test_cluster_incr_decr() {
            use mp_server::cache::{CommandBuilder, RedisConfig, UnifiedRedisClient};

            // 集群节点不需要密码
            let config = RedisConfig::cluster(cluster_nodes());

            let client = match UnifiedRedisClient::new(config).await {
                Ok(c) => c,
                Err(e) => {
                    println!("⚠️ 跳过测试 - 集群连接失败: {:?}", e);
                    return;
                }
            };

            let mut conn = client.get_connection().await.unwrap();

            let counter_key = "cluster:counter:visits";

            // 清理旧数据
            let cmd = CommandBuilder::del(&[counter_key]).build();
            conn.execute(&cmd).await.ok();

            // INCR
            let cmd = CommandBuilder::incr(counter_key).build();
            let val: i64 = conn.execute_typed(&cmd).await.unwrap();
            assert_eq!(val, 1);
            println!("✅ [Cluster] INCR {} = {}", counter_key, val);

            // INCRBY
            let cmd = CommandBuilder::incrby(counter_key, 99).build();
            let val: i64 = conn.execute_typed(&cmd).await.unwrap();
            assert_eq!(val, 100);
            println!("✅ [Cluster] INCRBY {} 99 = {}", counter_key, val);

            // DECR
            let cmd = CommandBuilder::decr(counter_key).build();
            let val: i64 = conn.execute_typed(&cmd).await.unwrap();
            assert_eq!(val, 99);
            println!("✅ [Cluster] DECR {} = {}", counter_key, val);

            // 清理
            let cmd = CommandBuilder::del(&[counter_key]).build();
            conn.execute(&cmd).await.unwrap();
            println!("✅ [Cluster] 计数器测试完成");
        }
    }

    // ========================================
    // 连接池测试
    // ========================================

    mod pool_tests {
        use super::*;

        #[tokio::test]
        async fn test_connection_pool() {
            use mp_server::cache::{CommandBuilder, ConnectionPool, RedisConfig};

            let mut config = RedisConfig::standalone(standalone_url());
            if !standalone_password().is_empty() {
                config.password = Some(standalone_password());
            }
            config.pool.max_size = 5;
            config.pool.min_idle = 2;

            let pool = match ConnectionPool::from_config(config).await {
                Ok(p) => p,
                Err(e) => {
                    println!("⚠️ 跳过测试 - 连接池创建失败: {:?}", e);
                    return;
                }
            };

            println!("✅ 连接池创建成功");
            println!("   池大小: {}", pool.size().await);
            println!("   可用许可: {}", pool.available_permits());

            // 从池中获取连接并执行命令
            {
                let mut conn = pool.get().await.unwrap();
                let cmd = CommandBuilder::set("test:pool:key", "pool_value")
                    .ex(60)
                    .build();
                conn.execute(&cmd).await.unwrap();
                println!("✅ 从池获取连接并执行命令成功");
            }

            // 连接已自动归还
            println!("   归还后可用许可: {}", pool.available_permits());

            // 并发测试
            let pool = std::sync::Arc::new(pool);
            let mut handles = vec![];

            for i in 0..10 {
                let pool = pool.clone();
                handles.push(tokio::spawn(async move {
                    let mut conn = pool.get().await.unwrap();
                    let cmd = CommandBuilder::incr(format!("test:pool:counter:{}", i % 3)).build();
                    conn.execute(&cmd).await.unwrap();
                }));
            }

            for handle in handles {
                handle.await.unwrap();
            }
            println!("✅ 并发测试完成");

            // 检查池指标
            let metrics = pool.metrics();
            use std::sync::atomic::Ordering;
            println!("   获取次数: {}", metrics.get_count.load(Ordering::Relaxed));
            println!(
                "   成功次数: {}",
                metrics.get_success_count.load(Ordering::Relaxed)
            );
            println!(
                "   复用次数: {}",
                metrics.reuse_count.load(Ordering::Relaxed)
            );

            // 清理
            {
                let mut conn = pool.get().await.unwrap();
                for i in 0..3 {
                    let cmd = CommandBuilder::del(&[&format!("test:pool:counter:{}", i)]).build();
                    conn.execute(&cmd).await.ok();
                }
                let cmd = CommandBuilder::del(&["test:pool:key"]).build();
                conn.execute(&cmd).await.ok();
            }
        }
    }

    // ========================================
    // 性能测试
    // ========================================

    mod benchmark_tests {
        use super::*;
        use std::time::Instant;

        #[tokio::test]
        async fn test_performance_set_get() {
            use mp_server::cache::{CommandBuilder, RedisConfig, UnifiedRedisClient};

            let mut config = RedisConfig::standalone(standalone_url());
            if !standalone_password().is_empty() {
                config.password = Some(standalone_password());
            }

            let client = match UnifiedRedisClient::new(config).await {
                Ok(c) => c,
                Err(e) => {
                    println!("⚠️ 跳过测试 - 连接失败: {:?}", e);
                    return;
                }
            };

            let mut conn = client.get_connection().await.unwrap();
            let iterations = 1000;

            // SET 性能测试
            let start = Instant::now();
            for i in 0..iterations {
                let cmd =
                    CommandBuilder::set(format!("bench:key:{}", i), format!("value{}", i)).build();
                conn.execute(&cmd).await.unwrap();
            }
            let set_duration = start.elapsed();
            println!(
                "✅ SET {} 次, 耗时: {:?}, QPS: {:.0}",
                iterations,
                set_duration,
                iterations as f64 / set_duration.as_secs_f64()
            );

            // GET 性能测试
            let start = Instant::now();
            for i in 0..iterations {
                let cmd = CommandBuilder::get(format!("bench:key:{}", i)).build();
                conn.execute(&cmd).await.unwrap();
            }
            let get_duration = start.elapsed();
            println!(
                "✅ GET {} 次, 耗时: {:?}, QPS: {:.0}",
                iterations,
                get_duration,
                iterations as f64 / get_duration.as_secs_f64()
            );

            // 清理
            for i in 0..iterations {
                let cmd = CommandBuilder::del(&[&format!("bench:key:{}", i)]).build();
                conn.execute(&cmd).await.ok();
            }

            // 输出指标
            let latency = client.metrics().get_latency_summary().await;
            println!("✅ 延迟统计:");
            println!("   平均: {:.2} ms", latency.avg_ms);
            println!("   P50: {:.2} ms", latency.p50_ms);
            println!("   P95: {:.2} ms", latency.p95_ms);
            println!("   P99: {:.2} ms", latency.p99_ms);
        }

        #[tokio::test]
        async fn test_performance_pipeline() {
            use mp_server::cache::{CommandBuilder, RedisConfig, UnifiedRedisClient};

            let mut config = RedisConfig::standalone(standalone_url());
            if !standalone_password().is_empty() {
                config.password = Some(standalone_password());
            }

            let client = match UnifiedRedisClient::new(config).await {
                Ok(c) => c,
                Err(e) => {
                    println!("⚠️ 跳过测试 - 连接失败: {:?}", e);
                    return;
                }
            };

            let mut conn = client.get_connection().await.unwrap();
            let iterations = 100;
            let batch_size = 100;

            let start = Instant::now();
            for batch in 0..iterations {
                let mut pipeline = CommandBuilder::pipeline();
                for i in 0..batch_size {
                    pipeline = pipeline.set(
                        format!("bench:pipeline:{}:{}", batch, i),
                        format!("value{}_{}", batch, i),
                    );
                }
                conn.execute_pipeline(&pipeline.build()).await.unwrap();
            }
            let duration = start.elapsed();

            let total_ops = iterations * batch_size;
            println!(
                "✅ Pipeline {} 批 x {} 命令 = {} 操作",
                iterations, batch_size, total_ops
            );
            println!(
                "   耗时: {:?}, QPS: {:.0}",
                duration,
                total_ops as f64 / duration.as_secs_f64()
            );

            // 清理
            for batch in 0..iterations {
                let mut pipeline = CommandBuilder::pipeline();
                for i in 0..batch_size {
                    pipeline = pipeline.del(format!("bench:pipeline:{}:{}", batch, i));
                }
                conn.execute_pipeline(&pipeline.build()).await.ok();
            }
        }
    }
}
