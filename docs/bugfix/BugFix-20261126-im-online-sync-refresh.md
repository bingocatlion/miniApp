# BF-20261126-30 持续在线的 v2 主连接没有定时刷新活跃记录

协议服务启动后推进一个小时，已同步主连接的 PostgreSQL 会话行仍然记录两天前的活跃时间。旧实现只在认证、选择主连接和同步调用时记录活跃。

- 协议节点按小时获取本机可推送的 v2 主连接，从认证绑定提取完整授权范围。按租户、宿主和授权键去重并分为最多 500 条的批次。
- 数据库在租户事务内刷新超过一天的现有记录，保留创建时间和首次同步时间。媒体、未同步、旧版和离线连接保持原记录。
- 刷新复用现有 IM PostgreSQL 池。单批失败记告警，后续批次继续执行。协议服务关闭时回收该任务。

回归使用应用了 core、IM 迁移和角色策略的 PostgreSQL 测试库。

```sh
DATABASE_URL="$TEST_PG_URL" cargo test --locked -p mp-server --features im,redis-cache \
  --lib should_refresh_only_pushable_v2_authorizations_until_server_shutdown
```
