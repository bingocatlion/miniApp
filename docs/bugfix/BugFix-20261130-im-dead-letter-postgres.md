# PostgreSQL 死信仓储在受限账号下的启动与写入

## 复现

PG17 应用 core 和 IM 迁移后，给运行账号授予 `ab_im_app`，保留 `search_path=public` 并确认账号没有任何目标 schema 的 `CREATE` 权限。原构造器尝试建表，数据库返回 `permission denied for schema public`。改用已迁移的表后，缺少租户上下文的原写入触发 `tenant context is unset`。

## 修复

- PostgreSQL 适配器迁入 `mp-im/postgres`，显式查询 `ab_im.updates_dead_letters`。构造器用空结果 SELECT 校验迁移字段。
- 写入按事件 app ID 解析租户，并只在该事务内设置租户上下文。迁移中的触发器继续根据应用绑定派生行的租户。
- 自动重放的到期扫描、领取标记和状态变更仅在各自事务内切换到 `ab_im_worker`。普通列表、取出和清理继续执行原连接权限。兼容平台保留原 Rust 导入和仓储配置入口。

## 回归

使用本地 PG17.12、生产迁移和 `WITH INHERIT FALSE, SET TRUE` 授权。验证受限账号打开仓储、按绑定租户写入、扫描到期记录并提交终态。再检查同一连接池的普通列表和取出看不到该记录，以及撤销 worker 授权后自动扫描失败。

```sh
cargo test --locked -p mp-server --features im,redis-cache,mq-nats \
  --test updates_postgres_runtime_test \
  postgres_dead_letter_store_uses_migrated_table_with_restricted_login -- --exact
```
