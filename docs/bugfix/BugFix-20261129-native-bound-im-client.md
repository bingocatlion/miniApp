# BF-20261129-92 · 原生绑定应用的 IM 入口

Rust 应用会话已有 `AppSession::im()`。UniFFI 没有对应入口。新增绑定合同在修复前运行失败，Swift 缺少 `func im() async throws`。

原生 `AppSession.im()` 在当前 SDK 工作线程打开 Wire2 会话。返回的 `ImClient` 使用该应用的出站队列、认证账号和推送通道。发件箱使用绑定应用的命名空间。宿主通过 `MpSdk.onHostLogout()` 退出。

两个宿主绑定在本地 Auth、PostgreSQL 17 和 WSS 上完成双向发送。网关确认的会话序号连续。第一端离线入队后，通过同应用会话重开连接并重放。重复提交复用回执，更改内容返回冲突。宿主退出清除其推送端点并使旧句柄失效，第二端仍可读取回执。

原生 FFI 有 IM 组合通过 171 项库测试和 2 项宿主合同。生成的 Swift 和 Kotlin 均暴露异步入口。移动宿主演示和 F5 预发由 F6 12.1 验收。 [实库合同](../../crates/mp-server/tests/im_platform_device_id_postgres_test.rs)
