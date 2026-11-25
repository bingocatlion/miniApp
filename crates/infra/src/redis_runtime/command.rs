//! 命令构建器模块
//!
//! 提供类型安全的 Redis 命令构建 API

use redis::{Cmd, Pipeline, ToRedisArgs};

/// Redis 命令构建器
///
/// 提供流畅的 API 来构建 Redis 命令
///
/// # 示例
///
/// ```rust,ignore
/// use crate::redis_runtime::CommandBuilder;
///
/// // SET 命令
/// let cmd = CommandBuilder::set("key", "value").ex(3600).build();
///
/// // GET 命令
/// let cmd = CommandBuilder::get("key").build();
///
/// // HSET 命令
/// let cmd = CommandBuilder::hset("hash", "field", "value").build();
/// ```
pub struct CommandBuilder {
    cmd: Cmd,
}

impl std::fmt::Debug for CommandBuilder {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CommandBuilder").finish()
    }
}

impl CommandBuilder {
    /// 创建新的命令构建器
    pub fn new() -> Self {
        Self { cmd: Cmd::new() }
    }

    /// 创建带命令名的构建器
    pub fn cmd(name: &str) -> Self {
        let mut cmd = Cmd::new();
        cmd.arg(name);
        Self { cmd }
    }

    /// 添加参数
    pub fn arg<T: ToRedisArgs>(mut self, arg: T) -> Self {
        self.cmd.arg(arg);
        self
    }

    /// 构建最终的命令
    pub fn build(self) -> Cmd {
        self.cmd
    }

    // ========================================
    // 字符串命令
    // ========================================

    /// SET key value
    pub fn set<K: ToRedisArgs, V: ToRedisArgs>(key: K, value: V) -> SetBuilder {
        let mut cmd = Cmd::new();
        cmd.arg("SET").arg(key).arg(value);
        SetBuilder { cmd }
    }

    /// GET key
    pub fn get<K: ToRedisArgs>(key: K) -> Self {
        let mut cmd = Cmd::new();
        cmd.arg("GET").arg(key);
        Self { cmd }
    }

    /// MGET key [key ...]
    pub fn mget<K: ToRedisArgs>(keys: &[K]) -> Self {
        let mut cmd = Cmd::new();
        cmd.arg("MGET");
        for key in keys {
            cmd.arg(key);
        }
        Self { cmd }
    }

    /// MSET key value [key value ...]
    pub fn mset<K: ToRedisArgs, V: ToRedisArgs>(pairs: &[(K, V)]) -> Self {
        let mut cmd = Cmd::new();
        cmd.arg("MSET");
        for (k, v) in pairs {
            cmd.arg(k).arg(v);
        }
        Self { cmd }
    }

    /// INCR key
    pub fn incr<K: ToRedisArgs>(key: K) -> Self {
        let mut cmd = Cmd::new();
        cmd.arg("INCR").arg(key);
        Self { cmd }
    }

    /// INCRBY key increment
    pub fn incrby<K: ToRedisArgs>(key: K, increment: i64) -> Self {
        let mut cmd = Cmd::new();
        cmd.arg("INCRBY").arg(key).arg(increment);
        Self { cmd }
    }

    /// DECR key
    pub fn decr<K: ToRedisArgs>(key: K) -> Self {
        let mut cmd = Cmd::new();
        cmd.arg("DECR").arg(key);
        Self { cmd }
    }

    /// APPEND key value
    pub fn append<K: ToRedisArgs, V: ToRedisArgs>(key: K, value: V) -> Self {
        let mut cmd = Cmd::new();
        cmd.arg("APPEND").arg(key).arg(value);
        Self { cmd }
    }

    /// STRLEN key
    pub fn strlen<K: ToRedisArgs>(key: K) -> Self {
        let mut cmd = Cmd::new();
        cmd.arg("STRLEN").arg(key);
        Self { cmd }
    }

    /// SETNX key value (SET if Not eXists)
    pub fn setnx<K: ToRedisArgs, V: ToRedisArgs>(key: K, value: V) -> Self {
        let mut cmd = Cmd::new();
        cmd.arg("SETNX").arg(key).arg(value);
        Self { cmd }
    }

    /// SETEX key seconds value
    pub fn setex<K: ToRedisArgs, V: ToRedisArgs>(key: K, seconds: u64, value: V) -> Self {
        let mut cmd = Cmd::new();
        cmd.arg("SETEX").arg(key).arg(seconds).arg(value);
        Self { cmd }
    }

    /// GETSET key value (deprecated in Redis 6.2, use SET ... GET)
    pub fn getset<K: ToRedisArgs, V: ToRedisArgs>(key: K, value: V) -> Self {
        let mut cmd = Cmd::new();
        cmd.arg("GETSET").arg(key).arg(value);
        Self { cmd }
    }

    // ========================================
    // 哈希命令
    // ========================================

    /// HSET key field value
    pub fn hset<K: ToRedisArgs, F: ToRedisArgs, V: ToRedisArgs>(
        key: K,
        field: F,
        value: V,
    ) -> Self {
        let mut cmd = Cmd::new();
        cmd.arg("HSET").arg(key).arg(field).arg(value);
        Self { cmd }
    }

    /// HGET key field
    pub fn hget<K: ToRedisArgs, F: ToRedisArgs>(key: K, field: F) -> Self {
        let mut cmd = Cmd::new();
        cmd.arg("HGET").arg(key).arg(field);
        Self { cmd }
    }

    /// HMSET key field value [field value ...]
    pub fn hmset<K: ToRedisArgs, F: ToRedisArgs, V: ToRedisArgs>(key: K, pairs: &[(F, V)]) -> Self {
        let mut cmd = Cmd::new();
        cmd.arg("HMSET").arg(key);
        for (f, v) in pairs {
            cmd.arg(f).arg(v);
        }
        Self { cmd }
    }

    /// HMGET key field [field ...]
    pub fn hmget<K: ToRedisArgs, F: ToRedisArgs>(key: K, fields: &[F]) -> Self {
        let mut cmd = Cmd::new();
        cmd.arg("HMGET").arg(key);
        for field in fields {
            cmd.arg(field);
        }
        Self { cmd }
    }

    /// HGETALL key
    pub fn hgetall<K: ToRedisArgs>(key: K) -> Self {
        let mut cmd = Cmd::new();
        cmd.arg("HGETALL").arg(key);
        Self { cmd }
    }

    /// HDEL key field [field ...]
    pub fn hdel<K: ToRedisArgs, F: ToRedisArgs>(key: K, fields: &[F]) -> Self {
        let mut cmd = Cmd::new();
        cmd.arg("HDEL").arg(key);
        for field in fields {
            cmd.arg(field);
        }
        Self { cmd }
    }

    /// HEXISTS key field
    pub fn hexists<K: ToRedisArgs, F: ToRedisArgs>(key: K, field: F) -> Self {
        let mut cmd = Cmd::new();
        cmd.arg("HEXISTS").arg(key).arg(field);
        Self { cmd }
    }

    /// HLEN key
    pub fn hlen<K: ToRedisArgs>(key: K) -> Self {
        let mut cmd = Cmd::new();
        cmd.arg("HLEN").arg(key);
        Self { cmd }
    }

    /// HINCRBY key field increment
    pub fn hincrby<K: ToRedisArgs, F: ToRedisArgs>(key: K, field: F, increment: i64) -> Self {
        let mut cmd = Cmd::new();
        cmd.arg("HINCRBY").arg(key).arg(field).arg(increment);
        Self { cmd }
    }

    // ========================================
    // 列表命令
    // ========================================

    /// LPUSH key value [value ...]
    pub fn lpush<K: ToRedisArgs, V: ToRedisArgs>(key: K, values: &[V]) -> Self {
        let mut cmd = Cmd::new();
        cmd.arg("LPUSH").arg(key);
        for v in values {
            cmd.arg(v);
        }
        Self { cmd }
    }

    /// RPUSH key value [value ...]
    pub fn rpush<K: ToRedisArgs, V: ToRedisArgs>(key: K, values: &[V]) -> Self {
        let mut cmd = Cmd::new();
        cmd.arg("RPUSH").arg(key);
        for v in values {
            cmd.arg(v);
        }
        Self { cmd }
    }

    /// LPOP key
    pub fn lpop<K: ToRedisArgs>(key: K) -> Self {
        let mut cmd = Cmd::new();
        cmd.arg("LPOP").arg(key);
        Self { cmd }
    }

    /// RPOP key
    pub fn rpop<K: ToRedisArgs>(key: K) -> Self {
        let mut cmd = Cmd::new();
        cmd.arg("RPOP").arg(key);
        Self { cmd }
    }

    /// LRANGE key start stop
    pub fn lrange<K: ToRedisArgs>(key: K, start: i64, stop: i64) -> Self {
        let mut cmd = Cmd::new();
        cmd.arg("LRANGE").arg(key).arg(start).arg(stop);
        Self { cmd }
    }

    /// LLEN key
    pub fn llen<K: ToRedisArgs>(key: K) -> Self {
        let mut cmd = Cmd::new();
        cmd.arg("LLEN").arg(key);
        Self { cmd }
    }

    /// LINDEX key index
    pub fn lindex<K: ToRedisArgs>(key: K, index: i64) -> Self {
        let mut cmd = Cmd::new();
        cmd.arg("LINDEX").arg(key).arg(index);
        Self { cmd }
    }

    /// LSET key index value
    pub fn lset<K: ToRedisArgs, V: ToRedisArgs>(key: K, index: i64, value: V) -> Self {
        let mut cmd = Cmd::new();
        cmd.arg("LSET").arg(key).arg(index).arg(value);
        Self { cmd }
    }

    /// LREM key count value
    pub fn lrem<K: ToRedisArgs, V: ToRedisArgs>(key: K, count: i64, value: V) -> Self {
        let mut cmd = Cmd::new();
        cmd.arg("LREM").arg(key).arg(count).arg(value);
        Self { cmd }
    }

    // ========================================
    // 集合命令
    // ========================================

    /// SADD key member [member ...]
    pub fn sadd<K: ToRedisArgs, M: ToRedisArgs>(key: K, members: &[M]) -> Self {
        let mut cmd = Cmd::new();
        cmd.arg("SADD").arg(key);
        for m in members {
            cmd.arg(m);
        }
        Self { cmd }
    }

    /// SREM key member [member ...]
    pub fn srem<K: ToRedisArgs, M: ToRedisArgs>(key: K, members: &[M]) -> Self {
        let mut cmd = Cmd::new();
        cmd.arg("SREM").arg(key);
        for m in members {
            cmd.arg(m);
        }
        Self { cmd }
    }

    /// SMEMBERS key
    pub fn smembers<K: ToRedisArgs>(key: K) -> Self {
        let mut cmd = Cmd::new();
        cmd.arg("SMEMBERS").arg(key);
        Self { cmd }
    }

    /// SISMEMBER key member
    pub fn sismember<K: ToRedisArgs, M: ToRedisArgs>(key: K, member: M) -> Self {
        let mut cmd = Cmd::new();
        cmd.arg("SISMEMBER").arg(key).arg(member);
        Self { cmd }
    }

    /// SCARD key
    pub fn scard<K: ToRedisArgs>(key: K) -> Self {
        let mut cmd = Cmd::new();
        cmd.arg("SCARD").arg(key);
        Self { cmd }
    }

    // ========================================
    // 有序集合命令
    // ========================================

    /// ZADD key score member [score member ...]
    pub fn zadd<K: ToRedisArgs, M: ToRedisArgs>(key: K, members: &[(f64, M)]) -> Self {
        let mut cmd = Cmd::new();
        cmd.arg("ZADD").arg(key);
        for (score, member) in members {
            cmd.arg(score).arg(member);
        }
        Self { cmd }
    }

    /// ZRANGE key start stop [WITHSCORES]
    pub fn zrange<K: ToRedisArgs>(key: K, start: i64, stop: i64, with_scores: bool) -> Self {
        let mut cmd = Cmd::new();
        cmd.arg("ZRANGE").arg(key).arg(start).arg(stop);
        if with_scores {
            cmd.arg("WITHSCORES");
        }
        Self { cmd }
    }

    /// ZREVRANGE key start stop [WITHSCORES]
    pub fn zrevrange<K: ToRedisArgs>(key: K, start: i64, stop: i64, with_scores: bool) -> Self {
        let mut cmd = Cmd::new();
        cmd.arg("ZREVRANGE").arg(key).arg(start).arg(stop);
        if with_scores {
            cmd.arg("WITHSCORES");
        }
        Self { cmd }
    }

    /// ZSCORE key member
    pub fn zscore<K: ToRedisArgs, M: ToRedisArgs>(key: K, member: M) -> Self {
        let mut cmd = Cmd::new();
        cmd.arg("ZSCORE").arg(key).arg(member);
        Self { cmd }
    }

    /// ZRANK key member
    pub fn zrank<K: ToRedisArgs, M: ToRedisArgs>(key: K, member: M) -> Self {
        let mut cmd = Cmd::new();
        cmd.arg("ZRANK").arg(key).arg(member);
        Self { cmd }
    }

    /// ZREM key member [member ...]
    pub fn zrem<K: ToRedisArgs, M: ToRedisArgs>(key: K, members: &[M]) -> Self {
        let mut cmd = Cmd::new();
        cmd.arg("ZREM").arg(key);
        for m in members {
            cmd.arg(m);
        }
        Self { cmd }
    }

    /// ZCARD key
    pub fn zcard<K: ToRedisArgs>(key: K) -> Self {
        let mut cmd = Cmd::new();
        cmd.arg("ZCARD").arg(key);
        Self { cmd }
    }

    // ========================================
    // 键命令
    // ========================================

    /// DEL key [key ...]
    pub fn del<K: ToRedisArgs>(keys: &[K]) -> Self {
        let mut cmd = Cmd::new();
        cmd.arg("DEL");
        for key in keys {
            cmd.arg(key);
        }
        Self { cmd }
    }

    /// EXISTS key [key ...]
    pub fn exists<K: ToRedisArgs>(keys: &[K]) -> Self {
        let mut cmd = Cmd::new();
        cmd.arg("EXISTS");
        for key in keys {
            cmd.arg(key);
        }
        Self { cmd }
    }

    /// EXPIRE key seconds
    pub fn expire<K: ToRedisArgs>(key: K, seconds: u64) -> Self {
        let mut cmd = Cmd::new();
        cmd.arg("EXPIRE").arg(key).arg(seconds);
        Self { cmd }
    }

    /// EXPIREAT key timestamp
    pub fn expireat<K: ToRedisArgs>(key: K, timestamp: i64) -> Self {
        let mut cmd = Cmd::new();
        cmd.arg("EXPIREAT").arg(key).arg(timestamp);
        Self { cmd }
    }

    /// TTL key
    pub fn ttl<K: ToRedisArgs>(key: K) -> Self {
        let mut cmd = Cmd::new();
        cmd.arg("TTL").arg(key);
        Self { cmd }
    }

    /// PTTL key
    pub fn pttl<K: ToRedisArgs>(key: K) -> Self {
        let mut cmd = Cmd::new();
        cmd.arg("PTTL").arg(key);
        Self { cmd }
    }

    /// PERSIST key
    pub fn persist<K: ToRedisArgs>(key: K) -> Self {
        let mut cmd = Cmd::new();
        cmd.arg("PERSIST").arg(key);
        Self { cmd }
    }

    /// RENAME key newkey
    pub fn rename<K: ToRedisArgs>(key: K, newkey: K) -> Self {
        let mut cmd = Cmd::new();
        cmd.arg("RENAME").arg(key).arg(newkey);
        Self { cmd }
    }

    /// TYPE key
    pub fn type_of<K: ToRedisArgs>(key: K) -> Self {
        let mut cmd = Cmd::new();
        cmd.arg("TYPE").arg(key);
        Self { cmd }
    }

    /// KEYS pattern
    pub fn keys<P: ToRedisArgs>(pattern: P) -> Self {
        let mut cmd = Cmd::new();
        cmd.arg("KEYS").arg(pattern);
        Self { cmd }
    }

    /// SCAN cursor [MATCH pattern] [COUNT count]
    pub fn scan(cursor: u64, pattern: Option<&str>, count: Option<u64>) -> Self {
        let mut cmd = Cmd::new();
        cmd.arg("SCAN").arg(cursor);
        if let Some(p) = pattern {
            cmd.arg("MATCH").arg(p);
        }
        if let Some(c) = count {
            cmd.arg("COUNT").arg(c);
        }
        Self { cmd }
    }

    // ========================================
    // 发布订阅
    // ========================================

    /// PUBLISH channel message
    pub fn publish<C: ToRedisArgs, M: ToRedisArgs>(channel: C, message: M) -> Self {
        let mut cmd = Cmd::new();
        cmd.arg("PUBLISH").arg(channel).arg(message);
        Self { cmd }
    }

    // ========================================
    // 服务器命令
    // ========================================

    /// PING [message]
    pub fn ping(message: Option<&str>) -> Self {
        let mut cmd = Cmd::new();
        cmd.arg("PING");
        if let Some(m) = message {
            cmd.arg(m);
        }
        Self { cmd }
    }

    /// INFO [section]
    pub fn info(section: Option<&str>) -> Self {
        let mut cmd = Cmd::new();
        cmd.arg("INFO");
        if let Some(s) = section {
            cmd.arg(s);
        }
        Self { cmd }
    }

    /// DBSIZE
    pub fn dbsize() -> Self {
        let mut cmd = Cmd::new();
        cmd.arg("DBSIZE");
        Self { cmd }
    }

    /// FLUSHDB [ASYNC]
    pub fn flushdb(async_mode: bool) -> Self {
        let mut cmd = Cmd::new();
        cmd.arg("FLUSHDB");
        if async_mode {
            cmd.arg("ASYNC");
        }
        Self { cmd }
    }

    // ========================================
    // 事务命令
    // ========================================

    /// WATCH key [key ...]
    pub fn watch<K: ToRedisArgs>(keys: &[K]) -> Self {
        let mut cmd = Cmd::new();
        cmd.arg("WATCH");
        for key in keys {
            cmd.arg(key);
        }
        Self { cmd }
    }

    /// UNWATCH
    pub fn unwatch() -> Self {
        let mut cmd = Cmd::new();
        cmd.arg("UNWATCH");
        Self { cmd }
    }

    // ========================================
    // 管道构建器
    // ========================================

    /// 创建管道构建器
    pub fn pipeline() -> PipelineBuilder {
        PipelineBuilder::new()
    }
}

impl Default for CommandBuilder {
    fn default() -> Self {
        Self::new()
    }
}

/// SET 命令构建器（支持额外选项）
pub struct SetBuilder {
    cmd: Cmd,
}

impl std::fmt::Debug for SetBuilder {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SetBuilder").finish()
    }
}

impl SetBuilder {
    /// EX seconds - 设置过期时间（秒）
    pub fn ex(mut self, seconds: u64) -> Self {
        self.cmd.arg("EX").arg(seconds);
        self
    }

    /// PX milliseconds - 设置过期时间（毫秒）
    pub fn px(mut self, milliseconds: u64) -> Self {
        self.cmd.arg("PX").arg(milliseconds);
        self
    }

    /// EXAT timestamp - 设置过期时间戳（秒）
    pub fn exat(mut self, timestamp: i64) -> Self {
        self.cmd.arg("EXAT").arg(timestamp);
        self
    }

    /// PXAT timestamp - 设置过期时间戳（毫秒）
    pub fn pxat(mut self, timestamp: i64) -> Self {
        self.cmd.arg("PXAT").arg(timestamp);
        self
    }

    /// NX - 仅当键不存在时设置
    pub fn nx(mut self) -> Self {
        self.cmd.arg("NX");
        self
    }

    /// XX - 仅当键存在时设置
    pub fn xx(mut self) -> Self {
        self.cmd.arg("XX");
        self
    }

    /// KEEPTTL - 保持现有的 TTL
    pub fn keepttl(mut self) -> Self {
        self.cmd.arg("KEEPTTL");
        self
    }

    /// GET - 返回旧值
    pub fn get(mut self) -> Self {
        self.cmd.arg("GET");
        self
    }

    /// 构建命令
    pub fn build(self) -> Cmd {
        self.cmd
    }
}

/// 管道构建器
pub struct PipelineBuilder {
    pipeline: Pipeline,
}

impl std::fmt::Debug for PipelineBuilder {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PipelineBuilder").finish()
    }
}

impl PipelineBuilder {
    /// 创建新的管道构建器
    pub fn new() -> Self {
        Self {
            pipeline: Pipeline::new(),
        }
    }

    /// 创建原子事务管道
    pub fn atomic() -> Self {
        Self {
            pipeline: Pipeline::with_capacity(10),
        }
    }

    /// 添加命令到管道
    pub fn add_command(mut self, cmd: &Cmd) -> Self {
        self.pipeline.add_command(cmd.clone());
        self
    }

    /// SET 命令
    pub fn set<K: ToRedisArgs, V: ToRedisArgs>(mut self, key: K, value: V) -> Self {
        self.pipeline.cmd("SET").arg(key).arg(value);
        self
    }

    /// SET 命令（带过期时间）
    pub fn setex<K: ToRedisArgs, V: ToRedisArgs>(mut self, key: K, seconds: u64, value: V) -> Self {
        self.pipeline.cmd("SETEX").arg(key).arg(seconds).arg(value);
        self
    }

    /// GET 命令
    pub fn get<K: ToRedisArgs>(mut self, key: K) -> Self {
        self.pipeline.cmd("GET").arg(key);
        self
    }

    /// DEL 命令
    pub fn del<K: ToRedisArgs>(mut self, key: K) -> Self {
        self.pipeline.cmd("DEL").arg(key);
        self
    }

    /// INCR 命令
    pub fn incr<K: ToRedisArgs>(mut self, key: K) -> Self {
        self.pipeline.cmd("INCR").arg(key);
        self
    }

    /// EXPIRE 命令
    pub fn expire<K: ToRedisArgs>(mut self, key: K, seconds: u64) -> Self {
        self.pipeline.cmd("EXPIRE").arg(key).arg(seconds);
        self
    }

    /// HSET 命令
    pub fn hset<K: ToRedisArgs, F: ToRedisArgs, V: ToRedisArgs>(
        mut self,
        key: K,
        field: F,
        value: V,
    ) -> Self {
        self.pipeline.cmd("HSET").arg(key).arg(field).arg(value);
        self
    }

    /// HGET 命令
    pub fn hget<K: ToRedisArgs, F: ToRedisArgs>(mut self, key: K, field: F) -> Self {
        self.pipeline.cmd("HGET").arg(key).arg(field);
        self
    }

    /// LPUSH 命令
    pub fn lpush<K: ToRedisArgs, V: ToRedisArgs>(mut self, key: K, value: V) -> Self {
        self.pipeline.cmd("LPUSH").arg(key).arg(value);
        self
    }

    /// RPUSH 命令
    pub fn rpush<K: ToRedisArgs, V: ToRedisArgs>(mut self, key: K, value: V) -> Self {
        self.pipeline.cmd("RPUSH").arg(key).arg(value);
        self
    }

    /// SADD 命令
    pub fn sadd<K: ToRedisArgs, M: ToRedisArgs>(mut self, key: K, member: M) -> Self {
        self.pipeline.cmd("SADD").arg(key).arg(member);
        self
    }

    /// ZADD 命令
    pub fn zadd<K: ToRedisArgs, M: ToRedisArgs>(mut self, key: K, score: f64, member: M) -> Self {
        self.pipeline.cmd("ZADD").arg(key).arg(score).arg(member);
        self
    }

    /// 构建管道
    pub fn build(self) -> Pipeline {
        self.pipeline
    }
}

impl Default for PipelineBuilder {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Encodes the plain SET command with its key and value.
    #[test]
    fn test_command_builder_set() {
        let cmd = CommandBuilder::set("key", "value").build();
        assert_eq!(
            cmd.get_packed_command(),
            b"*3\r\n$3\r\nSET\r\n$3\r\nkey\r\n$5\r\nvalue\r\n"
        );
    }

    /// Retains both the expiry and conditional creation flags on SET.
    #[test]
    fn test_set_with_options() {
        let cmd = CommandBuilder::set("key", "value").ex(3600).nx().build();
        assert_eq!(
            cmd.get_packed_command(),
            b"*6\r\n$3\r\nSET\r\n$3\r\nkey\r\n$5\r\nvalue\r\n$2\r\nEX\r\n$4\r\n3600\r\n$2\r\nNX\r\n"
        );
    }

    /// Packs pipeline commands in the caller's order.
    #[test]
    fn test_pipeline_builder() {
        let pipeline = CommandBuilder::pipeline()
            .set("key1", "value1")
            .set("key2", "value2")
            .get("key1")
            .build();
        assert_eq!(
            pipeline.get_packed_pipeline(),
            concat!(
                "*3\r\n$3\r\nSET\r\n$4\r\nkey1\r\n$6\r\nvalue1\r\n",
                "*3\r\n$3\r\nSET\r\n$4\r\nkey2\r\n$6\r\nvalue2\r\n",
                "*2\r\n$3\r\nGET\r\n$4\r\nkey1\r\n",
            )
            .as_bytes()
        );
    }
}
