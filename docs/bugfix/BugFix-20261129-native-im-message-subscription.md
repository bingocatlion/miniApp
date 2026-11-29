# BF-20261129-94 · 原生宿主的私聊消息订阅

原生绑定的生成合同复现 `bound native AppSession lacks a message subscription`。宿主原先只能从历史页读取收到的消息。

`AppSession.subscribeImMessages` 在当前应用票据上注册监听。消息同步事务提交后，监听器收到会话、64 位位置、作者和可用文本。订阅跨同一应用票据下的连接重建，外部回调在工作线程串行执行。队列最多保留 64 条通知，落后的监听器收到恢复历史的信号。取消和票据结束都会结束后续调度。

本机 Auth、PostgreSQL 17 和 WSS 合同验证在线消息通知、同一订阅顺序接收五条离线消息、重复取消，以及宿主退出后回调流结束。Swift 和 Kotlin 调用样例编译通过。原生绑定 174 项库测试与 2 项宿主合同通过。 [实库合同](../../crates/mp-server/tests/im_platform_device_id_postgres_test.rs) [宿主接口](../detailed-design/sdk/bindings.md)

核心 SDK 通过 1,110 项测试，保留 7 项原有忽略标记。新增用例验证缓冲溢出提示和撤销时丢弃待投递通知。
