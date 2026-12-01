# 独立 IM 网关的离线推送与端点结算

独立网关通过 PostgreSQL 提交消息，并使用本机回调和 Redis 转发。端点 outbox 在默认 Basu 模式由本机结算，选择共享 broker 后交给对应的派发器。旧启动代码用端点结算条件控制首次离线推送队列和重试任务。选择 NATS 后，消息仍能实时投递或由 PTS 补差，发送节点却不再提交离线推送任务。

本机提交的消息始终由独立网关评估离线推送。重试仍由既有重试开关和仓储租约控制。端点 outbox 的本机结算选择仍只用于设备令牌端点事件。

## 回归

测试用独立 Auth、本机 PostgreSQL、Redis 和两个 WSS 网关。发送节点选择 `UPDATES_EVENT_BUS_BACKEND=nats`，第二节点结算测试端点事件。离线消息提交后，通过 PostgreSQL 行为观察首次推送是否进入凭据查询。旧网关在 `first offline attempt must be waiting for the provider lookup` 断言失败。

合同保持凭据查询阻塞，等待网关收到停机后解除阻塞。使用测试端点并验证数据库中的 `provider_unavailable` 结果。源码包及镜像验收均选取这条合同。容器测试入口转发发送节点的总线设置。

同一组测试程序用修复后独立编译的网关复跑。本机两种端点设置的停机合同均写回首次外推结果。原有双网关合同也通过，覆盖一次跨节点实时送达、断线补齐五条与离线重试。测试端点的凭据查询和结果写回都在本机完成。

[本机进程合同](../../crates/mp-server/tests/im_platform_device_id_postgres_test/standalone_delivery.rs) [源码包入口](../../scripts/test/im-host-source-bundle-test.sh)
