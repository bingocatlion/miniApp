# F6 Android 原生账号到独立 Wire2 网关

Android SDK 提供 `MpNativeConsentUi(activity)`，由宿主在构建 SDK 前设置。宿主 IM 演示在原生账号模式中使用 `imWithConsent()`。首次打开 IM 时，Android 对话框展示签发方的应用名称、权限标题和说明，支持拒绝、返回键取消和批准。宿主关闭会话时取消尚未处理的界面请求。连接成功后显示 Wire2 验证的数字账号，退出时清除账号、会话和聊天内容。 [Android 宿主演示](../../examples/host-demo/android/README.md#原生账号登录)

API 34 ARM64 模拟器使用与当前生成接口匹配的本地 AAR。独立 `mp-server` 处理 Auth、分发及通知，`mp-im-gateway` 处理 Wire2 WSS。PostgreSQL 17 和 Redis 在一次性 Docker 环境运行。测试使用回环 ADB 映射，启动与清理都限定在指定设备和本轮端口。测试根证书只供 instrumentation 进程临时信任。

自动化测试驱动实际 Android IM 界面，用通知 worker 投递的验证码注册并拒绝授权。退出后以口令再次登录，取消首次授权提示后重试并允许。打开同一宿主 SDK 的聊天会话后，发送序号 1 并收到对端序号 2 的回复。两条消息均有提交回执。退出后界面清除，服务端查询核对当前设备授权失效、对端仍可用。对端退出后，数据库保留两条已提交消息并核对两枚已消费的验证码。 [验收脚本](../../examples/host-demo/android/app/src/androidTestNativeAccount/kotlin/co/mp/demo/android/NativeAccountDialogTest.kt)

## 本地复验

从仓库根目录运行。先用当前 SDK 构建并安装应用和测试 APK。选择一个隔离并使用英文系统界面的 Android 设备。

```sh
(cd examples/host-demo/android && ./gradlew --offline \
  -Pmp.demo.sdkAar="$MP_ANDROID_SDK_AAR" -Pmp.demo.sampleDir="$DIMINA_SAMPLE_DIR" \
  -Pmp.demo.nativeAccountProbe=true :app:assembleDebug :app:assembleDebugAndroidTest)
adb -s "$ANDROID_SERIAL" install -r examples/host-demo/android/app/build/outputs/apk/debug/app-debug.apk
adb -s "$ANDROID_SERIAL" install -r examples/host-demo/android/app/build/outputs/apk/androidTest/debug/app-debug-androidTest.apk

export CARGO_PROFILE_DEV_DEBUG=0 CARGO_PROFILE_TEST_DEBUG=0 CARGO_INCREMENTAL=0
cargo build --offline --locked -p mp-im --features gateway-bin --bin mp-im-gateway
MP_TEST_NATIVE_ANDROID_SERIAL="$ANDROID_SERIAL" \
MP_TEST_NATIVE_IM_GATEWAY_BIN="$PWD/target/debug/mp-im-gateway" \
  scripts/migrate/test-env.sh run -- cargo test --offline --locked -p mp-server \
  --no-default-features --features im,miniapp-sdk-oauth,miniapp-distribution,redis-cache \
  --test manifest_token_repository_postgres_contract_test -- \
  native_account_live::wire2::should_exchange_wire2_messages_after_android_native_account_login \
  --include-ignored --exact --nocapture
```

通过回执是 `ANDROID_NATIVE_ACCOUNT_WIRE2_PASS consent=approved online=2 receipts=2 revoked_hosts=2`。F6 4.7 持续跟踪物理设备和其余平台绑定。 [OpenSpec 任务](../../openspec/changes/f6-sdk-core-and-bindings/tasks.md)
