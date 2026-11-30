# 小程序 SDK 事件的宿主边界

小程序 SDK 事件要查询 `mp_miniapp.miniapp` 并写入分发收件箱和分析 outbox。旧的两个 IM 源码包二进制都列出 `dist.events.batch`，因为路由、写入服务和配额随 `diesel-backend` 装配。

`miniapp-distribution` 统一装配事件入口、写入服务和分发配额。IM 专用构建按通用 HTTP 配额处理未挂载路径。`mp-miniapp` 提供批次上限及事件校验。平台宿主继续负责宿主验签、租户范围、去重键、收件箱和分析 outbox 事务。

回归使用有效的小程序事件及宿主签名。IM 专用宿主在分发配额配置无效时仍能启动。未挂载路径受通用 HTTP 配额限制，返回 404 / 1002 且数据库没有写入。平台宿主继续处理重传、过滤越租户事件、回滚失败批次，并按密钥实施 120 次每分钟的配额。 [实库合同](../../crates/mp-server/tests/device_registration_route_postgres_contract_test.rs) [事件规则示例](../../crates/mp-miniapp/tests/event_ingestion.rs)

PostgreSQL 17.12 与隔离 Redis 上，IM 专用构建通过 21 项，默认平台构建通过 37 项。独立 `mp-miniapp` 通过 3 项。生成物检查、OpenSpec 验证及 IM 宿主依赖合同均通过。
