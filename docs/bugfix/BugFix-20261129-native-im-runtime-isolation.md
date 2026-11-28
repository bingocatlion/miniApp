# BF-20261129-26 · 原生 IM 实例执行器

## 复现

两个独立 `ImClient` 的运行时 ID 相同。Dart 接收平台凭据兑换失败回执时，回调在线程 `mp-sdk-ffi` 上执行。

## 修复

Rust Foundation 与原生绑定共用 `RuntimeHolder`。自建的运行时最多使用四个工作线程，线程名为 `mp-sdk-{instance}`。宿主注入的运行时按借用对象管理。原生 Wire2 连接及 SQLite outbox 通过 `ImClient` 的运行时调度。释放有连接的客户端时，断开任务将执行器保留至任务结束或 5 秒截止。

Dart 平台凭据构造直接将兑换提交到新客户端的执行器。接受请求后，通过已有的完成回调交付客户端句柄或错误。Dart 的已连接 outbox 操作通过所属客户端调度。

## 验证

- 对比两个实例的运行时 ID。释放第一个实例后，核对它的活动任务被取消，第二个实例仍可调度。 [原生 IM 示例](../../sdk/bindings-ffi/src/im_client.rs)
- 从真实 C ABI 提交无效 Auth origin，核对立即接受、错误回调及回调线程名。 [Dart C ABI 示例](../../sdk/bindings-ffi/src/dart_c_abi/im_platform.rs)
- Foundation 验收自建执行器的关闭和注入执行器的复用与隔离。 [Foundation 示例](../../sdk/core/tests/platform_foundation.rs)
