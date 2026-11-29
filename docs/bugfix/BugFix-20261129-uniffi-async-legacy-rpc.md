# BF-20261129-59 · UniFFI 旧版消息 RPC

## 复现

宿主 Tokio 任务提交结构有效的账号授权期限请求。旧绑定为取得协议会话同步进入实例的 Tokio 运行时，引发嵌套运行时 panic。

## 修复

频道举报、误判反馈及三个原始 protobuf 方法使用异步请求。输入验证和输出编码留在调用侧，协议动作交给实例执行器。账号和原始传输取自同一协议会话。Dart 旧入口暂用现有 C ABI 等待。

## 验证

原生宿主回归验证畸形 protobuf、缺少协议会话、无效举报参数和真实回环拒绝连接的错误分类。`messaging/client.rs` 的同步运行时等待零命中。Swift 和 Kotlin 恢复验收工具已更新调用。 [测试代码](../../sdk/bindings-ffi/src/messaging/client.rs)
