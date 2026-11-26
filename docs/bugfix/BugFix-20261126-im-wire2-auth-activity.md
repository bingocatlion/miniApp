# BF-20261126-29 v2 授权在首次同步前没有活跃记录

真实 WebSocket 完成 Noise 握手和 v2 凭证认证后，首个 RPC 发出前查询 PostgreSQL 没找到该授权的同步会话。会话行原先在首次同步时建立，认证时间与首次主连接分类都没有记录。

- 认证绑定后按租户、宿主、协议账号、设备和授权 UUID 插入缺少的行。同一授权后续使用凭证重连时保留已有时间。令牌恢复沿用已存在的授权。
- 普通与流式分发均从协议注册表读取角色。首次从 `Pending` 变为 `Normal` 时按一小时阈值刷新该授权。媒体连接保留原活跃记录。刷新无须已建立首次同步基线。
- PostgreSQL 写入走现有 IM 连接池和租户事务。写入失败记录脱敏日志并保留连接响应。

回归使用已应用 core、IM 迁移和角色策略的 PostgreSQL 测试库。

```sh
DATABASE_URL="$TEST_PG_URL" cargo test --locked -p mp-server --features im,redis-cache \
  --lib should_record_sync_activity_only_for_the_verified_login_and_main_role
```
