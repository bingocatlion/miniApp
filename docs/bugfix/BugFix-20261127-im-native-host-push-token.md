# BF-20261127-58 · 原生宿主设备令牌生命周期

Rust 内核已经会登记令牌和在退出前解绑。Swift、Kotlin 和 Dart 缺少接到这条链路的宿主入口。

## 宿主接口

`ImClient` 使用宿主签发的访问凭据、设备私钥和服务端信任配置打开 Wire2 会话。三端接收相同的凭据 JSON，其中含 `token`、`wire2_device_key`、`wire2_app_ref`，以及 `wire2_key_set` 和 `wire2_root_public_key` 或已可信固定的 `wire2_server_public_key`。

- `registerPushToken` 登记或换绑当前提供者的设备令牌。提供者包括 APNs、APNs Sandbox、FCM 和 Harmony。
- `onHostLogout` 先按已登记端点的版本解绑，再发送 Wire2 退出。解绑失败时保留原会话供宿主重试。成功退出后的重复调用幂等。
- 释放句柄关闭传输。宿主显式退出时调用 `onHostLogout`，让服务端存储也随之更新。

```swift
let im = try ImClient(appId: appId, serverUrl: serverUrl, credentialsJson: credentials)
try im.registerPushToken(provider: .apns, token: deviceToken)
try im.onHostLogout()
```

```kotlin
ImClient(appId, serverUrl, credentials).use { im ->
    im.registerPushToken(ImPushTokenProvider.FCM, deviceToken)
    im.onHostLogout()
}
```

```dart
final im = ImClient(
  appId: appId,
  serverUrl: serverUrl,
  credentialsJson: credentials,
);
try {
  im.registerPushToken(ImPushTokenProvider.fcm, deviceToken);
  im.onHostLogout();
} finally {
  im.dispose();
}
```

## 验收范围

RED 在原生 `ImClient` 构造处复现未实现。受限 PostgreSQL 和真实 Wire2 验证原生 SDK 的初次登记、换绑及退出后服务端令牌和刷新授权消失。宿主多账号编排和平台级 `AppSession.im()` 继续按 F6 验收。

实际 Dart VM 经 C ABI 复用同一宿主会话入口，验证登记、换绑、解绑和授权撤销。Swift 源码通过类型检查，Kotlin 源码编译生成类。PostgreSQL 端到端回归 14 例通过，Rust FFI 145 例通过及 2 项既有忽略。
