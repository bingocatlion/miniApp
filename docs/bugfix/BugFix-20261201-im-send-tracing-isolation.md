# IM 发送链路的并行 tracing 验收

- 日期 `2026-12-01`
- 影响 `messages_send_message_creates_core_observability_spans` 测试夹具

运行兼容宿主的消息 RPC 测试组时，默认并行度下有 298 项通过。发送观测测试收到了认证 span，但未捕获到 `message.route`，其预期数量为 1。串行运行同一份测试二进制，299 项全部通过。

tracing 在进程级缓存 callsite interest。同批其他发送测试会调用相同的代码。仅在设置线程级 subscriber 后重建缓存，默认并行运行仍复现同一断言。

夹具用当前测试二进制启动一个只执行该测试的子进程。子进程运行原来的 RPC 及全部 span 断言。父进程检查测试数量和退出码，子进程失败时保留原输出。

在 `diesel-backend,im,mq-nats` 构建下，消息 RPC 组以默认并行度连续复跑 10 次，每次 299 项全部通过。17 项已读相关回归也再次通过。

[测试源码](../../crates/mp-server/src/messaging/message_ops_handlers/tests/send.rs)
