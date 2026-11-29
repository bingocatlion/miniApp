# BF-20261129-54 · UniFFI 旧版消息创建

## 复现

在宿主 Tokio 任务直接构造 `MessagingClient`。旧构造器同步进入认证对象拥有的 SDK 执行器，导致嵌套运行时 panic。

## 修复

默认使用异步 `MessagingClient.create`，保留可等待的 `newWithStorageConfig`。目录创建和检验由阻塞线程执行，类型化错误回到调用点再映射。初始化继承认证实例的运行时。Swift 与 Kotlin 恢复验收工具等待构造和事件轮询。Dart 的等候桥随剩余 C ABI 迁移更新。

## 验证

回归覆盖外部执行器直接创建、认证与消息共享执行器、自定义存储目录创建以及已经存在的文件路径被拒绝。错误保留 `storage_path must be a directory` 详情。 [测试代码](../../sdk/bindings-ffi/src/messaging/client.rs)
