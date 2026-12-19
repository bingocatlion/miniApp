# 设备会话的 Host Key 签发环境

开发者 sandbox 授权需要知道设备会话由哪个环境的 Host Key 签发。迁移前，PG17 上仍有效的设备会话回归报缺少签发环境字段。0057 增加可空的 `host_key_environment`，使用既有的数据库环境域。Auth 在验签后从请求的 Host Key 上下文读取环境，并把环境和令牌摘要一次写入。存量会话保留空值，设备会话查找和响应保持兼容。 [ADR-0011](../adr/0011-device-session-host-key-environment.md)

本机 Docker PostgreSQL 17.12 应用 core 迁移、服务角色与 RLS 后，从生产 Rust 查询提取签发 SQL，以受限 `mp_auth_app` 执行。验证了 `sandbox`、`production`、非法环境拒绝及跨租户不可读。迁移正向、回滚、再应用均通过，三条会话记录保持可解析。Diesel 从实际数据库生成的字段为 `Nullable<Text>`。

0057 的增量检查及迁移锁检查通过。全量增量检查测试在本次修改前后均报既有 0015 outbox 迁移的两个索引未使用 `CONCURRENTLY`。

磁盘空间恢复后，Auth 类型检查、设备会话仓库和签名 HTTP 合同共六项通过。用生产 Host Key 签名的请求即使携带 sandbox 字段，写入的仍是生产环境。开发者授权已使用此字段校验 sandbox。F7 9.3 仍待同意、兑换和桥接验收。 [补验记录](BugFix-20261202-developer-oauth-authorize.md)
