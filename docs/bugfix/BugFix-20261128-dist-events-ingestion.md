# BF-20261128-64 · SDK 批次写入分发服务

## 复现

原生 SDK 的签名合同已能发送事件。在真实 API 中提交 500 条合法事件时返回 HTTP 404 和 1002。挂载契约路由后，新租户的首批仍返回 503。PG17 记录了受限分发角色调用 `mp_auth.initialize_tenant_key` 的权限错误。

## 修复

分发角色经现有函数为当前租户一次性初始化 KMS 密钥信封。服务端对设备号计算租户 HMAC，在同一租户事务写入收件箱与分析 outbox。重传通过现有分析去重触发器合并，已计入回执的事件可以由 SDK 出队。

## 验证

`device_registration_route_postgres_contract_test::events_batch_test` 以受限角色运行真实 API 和 PG17。验证原生 SDK 收到成功回执后队列为空，500 条通过、501 条和超过 1 MiB 拒绝、无效签名拒绝、跨租户事件丢弃、同一批重传只增加一次分析事件、收件失败回滚 outbox、每 Host Key 第 121 次请求返回 429。
