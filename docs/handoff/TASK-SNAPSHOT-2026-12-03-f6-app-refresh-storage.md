# F6 应用 OAuth 刷新凭据安全存储

Rust `MpSdkBuilder::secure_credential_store` 接收由宿主实现的受保护存储端口。SDK 将授予 `offline_access` 的刷新凭据存入该端口。记录按环境、宿主标识、SDK 存储根和登记设备分区，同一记录内再按账号、应用和 scope 集合隔离。 [SDK 设计](../detailed-design/sdk/mp-sdk-core.md)

重新启动先验票和绑定新设备会话，之后才可恢复应用刷新凭据。单飞刷新在网络兑换前提交旧记录的删除。兑换结果不确定时，下一次获取走新的授权。普通关闭保留可以恢复的刷新凭据，解绑删除对应应用的凭据，退出清理该宿主的记录。

## 测试证据

- 新合同首次跑到显式未实现桩，输出 `not implemented: secure application token storage is not wired`。
- 签名 HTTP 合同在首次兑换、普通关闭、同一设备重新登记和账号绑定后，核对十个并发获取共用一次刷新请求。请求前旧令牌已从测试存储移除。
- 存储拒绝删除时，网络端没有收到刷新请求。后续兑换返回 503 后，旧令牌已经退役，再次请求使用新授权码。
- 保留应用数据的单应用解绑只清除该应用凭据，原句柄返回 9010，另一个应用的令牌仍然可用。宿主退出清除该环境的刷新凭据。

本轮通过 35 项设备会话合同和 15 项桥接合同，其中包括 SC-03 的十路 1101 单飞刷新。

测试使用内存替身记录存储提交，网络使用本机签名合同。平台 Keychain、Android Keystore、Harmony Asset 的宿主适配和真机持久化验收仍待完成。Flutter 宿主端到端按 F6 设计由 MVP 跟踪。 [回归合同](../../sdk/core/tests/support/persisted_app_tokens.rs) [任务进度](../../openspec/changes/f6-sdk-core-and-bindings/tasks.md)

## 复验

```sh
export CARGO_PROFILE_DEV_DEBUG=0 CARGO_PROFILE_TEST_DEBUG=0 CARGO_INCREMENTAL=0
cargo test --offline --locked -p mp-sdk-core --no-default-features \
  --features im,updates,request,rustls-tls --test platform_device_session --test bridge_fixtures
cargo check --offline --locked -p mp-sdk-wasm --target wasm32-unknown-unknown
cargo check --offline --locked -p mp-sdk-core --no-default-features
openspec validate f6-sdk-core-and-bindings --strict
```
