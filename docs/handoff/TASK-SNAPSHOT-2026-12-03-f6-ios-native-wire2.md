# F6 iOS 原生账号登录到独立 Wire2 网关

Swift 和 Kotlin 新增 `MpSdkBuilder.setConsentUi`。受信宿主在自己的 UI 线程展示签发方提供的应用名称及权限，交回一次授权决定。空回调和重复完成都有回归测试。已绑定应用用 `imWithConsent()` 发起交互式连接，只在授权必需时申请 `im.session`。拒绝返回 9003，允许后使用原应用绑定连接。 [绑定接口](../detailed-design/sdk/bindings.md#swift-和-kotlin-原生账号)

iOS 演示的原生账号模式使用共用 SwiftUI 登录表单和授权界面。ARM64 iOS 27.2 模拟器使用由同一源码版本生成的 Swift 接口与原生静态库。本机独立 `mp-server` 提供真实 Auth、分发及通知 worker，`mp-im-gateway` 提供真实 Wire2 WSS。两者使用隔离 Docker PostgreSQL 17 和 Redis。

XCUITest 通过实际送达的验证码注册，退出后在同一 SDK 实例中用口令登录。对端账号通过另一个 SDK 连上网关。iOS 首次拒绝授权返回 9003，重试后同意并连接。iOS 发送的消息在对端按序号 1 到达，iOS 收到对端序号 2 的回复。两条发送均核对服务器提交回执。退出后旧 IM 句柄失效，数据库确认 iOS 的原 Wire2 授权失效，独立对端保留权限直到它退出。 [验收用例](../../examples/host-demo/ios/Tests/Fixtures/NativeAccountUITests.swift)

## 本地复验

按 iOS 宿主说明准备同批原生静态库和生成接口，构建 `.xctestrun`，使用隔离且界面语言为英文的模拟器。下列命令在仓库根目录执行。 [iOS 测试构建](../../examples/host-demo/ios/README.md#原生账号登录合同)

```sh
export CARGO_PROFILE_DEV_DEBUG=0 CARGO_PROFILE_TEST_DEBUG=0 CARGO_INCREMENTAL=0
cargo build --offline --locked -p mp-im --features gateway-bin --bin mp-im-gateway

MP_TEST_NATIVE_IOS_XCTESTRUN="$xctestrun" \
MP_TEST_NATIVE_IOS_SIMULATOR="$simulator_id" \
MP_TEST_NATIVE_IM_GATEWAY_BIN="$PWD/target/debug/mp-im-gateway" \
  scripts/migrate/test-env.sh run -- cargo test --offline --locked -p mp-server \
  --no-default-features --features im,miniapp-sdk-oauth,miniapp-distribution,redis-cache \
  --test manifest_token_repository_postgres_contract_test -- \
  native_account_live::wire2::should_exchange_wire2_messages_after_ios_native_account_login \
  --include-ignored --exact --nocapture
```

通过时输出 `IOS_NATIVE_ACCOUNT_WIRE2_PASS consent=approved online=2 receipts=2 revoked_hosts=2`。F6 4.7 继续跟踪 Android 端到端、移动端物理设备和其他平台绑定。 [OpenSpec 任务](../../openspec/changes/f6-sdk-core-and-bindings/tasks.md)
