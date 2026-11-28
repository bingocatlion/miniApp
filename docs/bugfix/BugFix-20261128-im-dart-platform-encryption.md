# Dart 平台 IM 的加密模式选择

平台 IM 支持 PLAIN。Dart 宿主调用 `ImClient.fromPlatform` 时，可通过 `encryption` 指定模式，省略时使用 `ImEncryption.plain`。

`ImEncryption.e2ee` 在初始化原生库或调用宿主签名之前返回 `ApiError(9012)`。这个位置同时覆盖无可用原生库及无有效设备凭据的拒绝场景。显式 PLAIN 继续通过真实 WSS 交换、续期和退出。

新增回归先断言未实现桩与预期的 9012 不符，再校验实际返回码和签名回调调用次数为零。实际 Dart 与 PG17 合同调用显式 PLAIN，验证认证、FCM 登记及退出后端点解绑。
