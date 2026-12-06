# Android Dimina 宿主演示

宿主通过 Dimina v1.8.0 的公开启动入口打开安装包内的 WeUI 示例。Gradle 从本机 Dimina 示例目录复制 `config.json` 和 ZIP 到 APK 的 `assets/jsapp`。Gradle 依赖使用已发布的 JitPack AAR。

## 本机启动

准备 JDK 17、Android SDK 36、支持 ARM64 的 Android API 26+ 设备、启用 host 和 IM 的平台 SDK AAR，以及 Dimina 的 `shared/jsapp/wx92269e3b2f304afc` 目录。若 Dimina 参考检出位于仓库的 `dimina/`，可以省略 `-Pmp.demo.sampleDir`。SDK AAR 位于 `sdk/platforms/android/build/outputs/aar/mp-sdk-android-release.aar` 时可省略 `-Pmp.demo.sdkAar`。从同一源码版本构建绑定与 AAR，见[平台 SDK](../../../sdk/platforms/android/README.md)。

```sh
./gradlew -Pmp.demo.sampleDir="$DIMINA_SAMPLE_DIR" -Pmp.demo.sdkAar="$MP_ANDROID_SDK_AAR" :app:installDebug
```

在设备上打开“小程序 Android 宿主”，点击“启动示例小程序”。首页应显示以“WeUI 是一套”开头的正文。安装完成后，内置包可以离线启动。

## 仪器测试

选定本机 Android 设备，将其序列号设为 `ANDROID_SERIAL`。

```sh
./gradlew -Pmp.demo.sampleDir="$DIMINA_SAMPLE_DIR" -Pmp.demo.sdkAar="$MP_ANDROID_SDK_AAR" :app:connectedCheck
```

也可直接安装同一套 APK 并通过 ADB 运行测试。

```sh
./gradlew -Pmp.demo.sampleDir="$DIMINA_SAMPLE_DIR" -Pmp.demo.sdkAar="$MP_ANDROID_SDK_AAR" :app:assembleDebug :app:assembleDebugAndroidTest
adb -s "$ANDROID_SERIAL" install -r app/build/outputs/apk/debug/app-debug.apk
adb -s "$ANDROID_SERIAL" install -r app/build/outputs/apk/androidTest/debug/app-debug-androidTest.apk
adb -s "$ANDROID_SERIAL" shell am instrument -w \
  -e class co.mp.demo.android.SampleLaunchTest \
  co.mp.demo.android.test/androidx.test.runner.AndroidJUnitRunner
```

2026-12-02，API 34 ARM64 模拟器上的 `:app:connectedCheck` 通过两项测试，确认宿主实际显示 WeUI 首页，未配置 IM 时显示配置提示。参见[验收回执](../../../docs/gates/evidence/f7-local-android-host-im-6b195e17/receipt.json)。

## 宿主私聊

1. 使用本机分发与 Auth 环境的已登记宿主和设备，准备单个 Android 账号的授权配置。需要 `app_id`、`base_url`、`host_key`、`host_secret`、`host_user_token`、`wire_app_ref`、`signer_seed` 和 `noise_key`。两个私钥字段使用 32 个无符号字节的 JSON 数组。配置仅用于本地可信测试，使用独立测试账号和签名材料。独立 Auth 入口可另配 `auth_issuer`。
2. 将配置放到 Debug 安装的应用私有目录。先按需对本机 Auth 与 Wire2 的监听端口设置 `adb reverse`。Wire2 证书须被测试设备信任。

   ```sh
   adb -s "$ANDROID_SERIAL" shell -T 'run-as co.mp.demo.android mkdir -p files'
   adb -s "$ANDROID_SERIAL" shell -T 'run-as co.mp.demo.android sh -c "umask 077; cat > files/im-host.json"' < "$MP_IM_HOST_PROFILE"
   ```

3. 打开“宿主内 IM”并点击“连接 / 重连”。界面进入在线后，填写 `dm:<较小账号 ID>:<较大账号 ID>`，发送消息或打开会话历史。界面在服务器确认序号后标记“已发送”。对方消息到达时，空白会话栏会填入实际会话 ID。退出会撤销当前宿主会话并清空界面。

### 原生账号登录

在应用私有的 `im-host.json` 中设置 `"native_account": true`，即可在“宿主内 IM”的“连接 / 重连”操作中使用原生账号。该模式可以省略 `host_user_token`。发布应用和宿主仍需在本地 Auth 启用相关权限，配置的邮件或短信网关负责投递验证码。有效启动票据需要登录时，宿主会显示注册、口令和验证码界面。认证后 SDK 使用原票据继续绑定。首次需要 `im.session` 时，受信宿主展示签发方的权限说明。拒绝或取消后可以重试。连接成功后显示经 Wire2 验证的数字账号，可与对端账号组成私聊引用。

使用当前 Android SDK AAR 和 `-Pmp.demo.nativeAccountProbe=true` 构建并安装 `:app:assembleDebug` 与 `:app:assembleDebugAndroidTest`。使用隔离的 API 34 ARM64 模拟器，将模拟器语言设为英文并设置 `MP_TEST_NATIVE_ANDROID_SERIAL` 指向该设备。从仓库根目录运行下列真实本地合同。它自动创建并移除本轮 ADB 回环映射。

```sh
scripts/migrate/test-env.sh run -- cargo test --offline --locked -p mp-server \
  --no-default-features --features miniapp-sdk-oauth,miniapp-distribution,redis-cache \
  --test manifest_token_repository_postgres_contract_test \
  native_account_live::should_complete_live_native_account_in_android_dialog -- --ignored --exact
```

使用同一套测试 APK，可以继续联调独立 Wire2 网关上的首次授权与双向私聊。将 `MP_TEST_NATIVE_IM_GATEWAY_BIN` 设为同版本独立网关的绝对路径，增加测试的 `im` feature，并选择 `native_account_live::wire2::should_exchange_wire2_messages_after_android_native_account_login`。 [构建、复验命令和回执](../../../docs/handoff/TASK-SNAPSHOT-2026-12-03-f6-android-native-wire2.md)

### 本机双账号回归

准备一次性的 PostgreSQL 17 测试库和已经构建的 F6 IM 合同测试二进制。运行器给两个 Activity 提供独立的短期宿主身份、应用私有目录和只供测试进程使用的 TLS 信任。它读取真实的 Android 控件状态并在本机 Auth 与 Wire2 上断开及恢复连接。

在仓库根目录运行下面的命令。ADB 仅操作指定测试设备。

```sh
(cd examples/host-demo/android && ./gradlew \
  -Pmp.demo.sampleDir="$DIMINA_SAMPLE_DIR" -Pmp.demo.sdkAar="$MP_ANDROID_SDK_AAR" \
  -Pmp.demo.imProbe=true :app:assembleDebug :app:assembleDebugAndroidTest)
TEST_DATABASE_URL="$TEST_DATABASE_URL" scripts/test/android-im-probe.py \
  --serial "$ANDROID_SERIAL" --test-binary "$IM_PLATFORM_TEST_BINARY" \
  --demo-app-apk examples/host-demo/android/app/build/outputs/apk/debug/app-debug.apk \
  --apk examples/host-demo/android/app/build/outputs/apk/androidTest/debug/app-debug-androidTest.apk
```

回执 `BOUND_ANDROID_IM_PASS hosts=2 online=2 offline=5 history=5` 表示两个 Android 宿主界面已在本机联调通过，包含退出后的界面清理。物理双设备和四端合并验收由 F7 12.1 继续跟踪。

### 后台通知与私聊恢复

在 Firebase 中登记与 APK 应用 ID 一致的 Android 应用。用 Gradle 用户属性 `mp.demo.firebaseAppId`、`mp.demo.firebaseSenderId`、`mp.demo.firebaseProjectId`、`mp.demo.firebaseApiKey` 分别提供 Firebase 配置中的 `mobilesdk_app_id`、`project_number`、`project_id` 和 `current_key`。四项都留空时，演示仍可连接 IM 和执行本机系统通知测试。FCM 服务端凭据配置在服务端。 [Firebase Android 配置](https://firebase.google.com/docs/cloud-messaging/android/get-started)

连接“宿主内 IM”，点击“启用系统通知”并允许系统通知。收到的 FCM token 通过当前已绑定的 IM 会话登记，后续换发由 FCM 回调传递。按 Home 键后宿主暂停 Wire2。点击通知时，启动页把 `session_ref` 交给 IM 页。当前账号重连并完成同步后，SDK 解析会话引用并读取历史。 [FCM 后台消息行为](https://firebase.google.com/docs/cloud-messaging/android/receive-messages)

本机 Android 合同复用上节的 APK 和 PostgreSQL 环境，并通过 Swift 模拟器探针发送消息。为 iOS 探针设置 `MP_F7_IOS_SIMULATOR`，将 `IOS_PEER_RUNNER` 指向执行该探针的脚本。测试在应用没有预置私有 `files/im-host.json` 的 Android 模拟器上运行，以便创建并清理本轮的独立账号配置。

```sh
scripts/migrate/test-env.sh run -- scripts/test/android-im-probe.py \
  --serial "$ANDROID_SERIAL" --test-binary "$IM_PLATFORM_TEST_BINARY" \
  --demo-app-apk examples/host-demo/android/app/build/outputs/apk/debug/app-debug.apk \
  --apk examples/host-demo/android/app/build/outputs/apk/androidTest/debug/app-debug-androidTest.apk \
  --push-peer "$IOS_PEER_RUNNER"
```

用例在通知栏实际点击包含持久化私聊引用的本机通知，核对网关在线数、自动重连及五条离线消息。实际 FCM 送达由 F7 12.3 真机验收覆盖。

### Android 与 iOS 跨端界面

保留本机 PostgreSQL、Android 演示 APK、测试 APK 和 Rust 合同二进制。另准备 iOS 的签名模拟器探针、网络界面测试配置和专用模拟器。两个账号由同一次服务端夹具签发授权。 [iOS 测试构建](../ios/README.md#模拟器界面收发合同)

```sh
TEST_DATABASE_URL="$TEST_DATABASE_URL" \
MP_F7_IOS_SIMULATOR="$simulator_id" MP_F7_IOS_NATIVE_PEER="$simulator_probe_runner" \
MP_F7_IOS_XCTESTRUN="$network_xctestrun" MP_F7_IOS_RESULT="$demo_build/cross-im.xcresult" \
MP_F7_IOS_TEST_LOG="$demo_build/cross-im-ios.log" \
scripts/test/android-im-probe.py --with-ios-ui \
  --serial "$ANDROID_SERIAL" --test-binary "$IM_PLATFORM_TEST_BINARY" \
  --demo-app-apk examples/host-demo/android/app/build/outputs/apk/debug/app-debug.apk \
  --apk examples/host-demo/android/app/build/outputs/apk/androidTest/debug/app-debug-androidTest.apk
```

回执 `BOUND_ANDROID_IOS_IM_PASS` 需要 Android 和 iOS 两个界面在线互发消息。合同切断 Android 的 Wire2 连接，由 iOS 发送五条消息，Android 重连后核对消息回补、历史位置和退出时清理。服务端按同一会话核对持久位置。

验证独立部署时，使用启用了 `im,redis-cache` 的合同二进制，并在同一命令加上 `--standalone-gateway`。将 `MP_TEST_STANDALONE_AUTH_BIN` 设为 `mp-server` 的绝对路径，将 `MP_TEST_STANDALONE_GATEWAY_BIN` 设为独立 `mp-im-gateway` 的绝对路径。二进制和传给 `MP_TEST_MIGRATE_BIN` 的可选迁移程序应从同一检出构建。未设置迁移程序时，合同使用内置迁移 runner。使用 `scripts/migrate/test-env.sh run --` 为命令提供一次性 PostgreSQL 与 Redis。 [独立网关构建](../../../docs/detailed-design/services/mp-im.md#独立可执行入口)

独立模式由 Auth 进程签发 Wire2 凭据，独立网关进程读取 PostgreSQL 并投递更新。测试保留同样的两个界面和消息位置断言，并从独立网关日志核对 WebSocket 投递。成功回执包含 `BOUND_ANDROID_IOS_STANDALONE_PASS`。

### Android SDK 冷启动与主线程基线

复用前面的 Android 演示和测试 APK。使用一次性本机 PostgreSQL 和启用 `im` 的 `im_platform_device_id_postgres_test` 二进制。

```sh
TEST_DATABASE_URL="$TEST_DATABASE_URL" scripts/test/android-im-probe.py --sdk-perf \
  --serial "$ANDROID_SERIAL" --test-binary "$IM_PLATFORM_TEST_BINARY" \
  --demo-app-apk examples/host-demo/android/app/build/outputs/apk/debug/app-debug.apk \
  --apk examples/host-demo/android/app/build/outputs/apk/androidTest/debug/app-debug-androidTest.apk
```

每次仪器运行从新进程及空 SDK 目录开始。测试计量首次构建 SDK 的总时间，再从主 Looper 连续进行 20 次签名启动、应用绑定和 SDK Store 写后读。Android `Trace` 标记 SDK 在主 Looper 上每段连续执行的窗口，16 ms 门禁排除协程挂起后等待。`FrameMetrics.TOTAL_DURATION` 单独记录窗口帧总耗时。 [实测基线](../../../sdk/perf-baseline.json)

## 宿主 P2P

使用 `MP_P2P_IROH=true` 构建与当前源码匹配的 Android SDK AAR，再显式启用演示的 P2P 入口。 [SDK 构建](../../../sdk/platforms/android/README.md)

独立 Android 宿主在创建 P2P SDK 前调用 `MpAndroidRuntime.initialize(applicationContext)` 并检查初始化状态。演示在绑定前完成这一步，为 Iroh 的 Android DNS 查询提供进程级 JVM 和应用 Context。

```sh
./gradlew -Pmp.demo.p2p=true -Pmp.demo.sampleDir="$DIMINA_SAMPLE_DIR" \
  -Pmp.demo.sdkAar="$MP_ANDROID_P2P_AAR" \
  :app:testDebugUnitTest :app:assembleDebug :app:assembleDebugAndroidTest
```

将[宿主私聊](#宿主私聊)同格式的授权配置装到应用私有目录，给两端分别配置已登记的设备。发布的小程序需要启用原生 `p2p` 能力，租户也需要允许签发设备证书。

```sh
adb -s "$ANDROID_SERIAL" install -r app/build/outputs/apk/debug/app-debug.apk
adb -s "$ANDROID_SERIAL" shell -T 'run-as co.mp.demo.android mkdir -p files'
adb -s "$ANDROID_SERIAL" shell -T 'run-as co.mp.demo.android sh -c "umask 077; cat > files/p2p-host.json"' < "$MP_P2P_HOST_PROFILE"
```

两端打开“宿主内 P2P”，绑定会话并开启监听。一端点击“发现设备”并选择另一端，粘贴已保护数据的标准 Base64，发送后界面显示直连或进入设备邮箱的回执和 trace ID。对端可读取直连消息，或同步设备邮箱、检查取回内容后确认当前批次。确认前再次同步仍可取回该批次。“关闭 P2P 会话”释放监听和连接，回到可重新绑定的状态。

输入接受 1–65,536 字节已加密数据的标准、有填充的 Base64。收件端显示同一格式，可用于核对两端字节。下方命令生成 Android 和 iOS 共用的 1 KiB 测试样本。

```sh
python3 -c 'import base64; print(base64.b64encode(bytes([0x6e])*1024).decode())'
```

### 本机 P2P 回归

准备一次性 PostgreSQL 17 测试库，在仓库根目录构建合同并运行上面生成的 Android APK。ADB 与 Auth/Wire2 测试服务都使用明确的回环地址。用于验收直连的设备之间也须能通过本机网络访问。

```sh
cargo test --locked -p mp-server --no-default-features \
  --features im,miniapp-distribution,miniapp-sdk-oauth,protocol-storage-postgres \
  --test im_platform_device_id_postgres_test --no-run
TEST_DATABASE_URL="$TEST_DATABASE_URL" scripts/test/android-im-probe.py --p2p \
  --serial "$ANDROID_SERIAL" --test-binary "$P2P_PLATFORM_TEST_BINARY" \
  --demo-app-apk examples/host-demo/android/app/build/outputs/apk/debug/app-debug.apk \
  --apk examples/host-demo/android/app/build/outputs/apk/androidTest/debug/app-debug-androidTest.apk
```

合同检查已登记监听端点、发现和失效事件、1 KiB 直连收发、离线邮箱入库、重启后取回与重复确认。

将命令中的 `--p2p` 改为 `--p2p-ui`，即可检查接收方的实际界面。发送方继续使用生成的 Kotlin 绑定。探针通过接收方界面开启监听、读取直连消息，关闭再进入页面后连续两次同步同一邮箱项，确认后再同步并核对空列表。该模式需要专用模拟器上的空白演示配置。若两个会话运行于同一模拟器，可在临时 SDK 源码上应用 [Iroh 回环补丁](../ios/Tests/Fixtures/iroh-loopback-simulator.patch)，用回环直连且禁用公网中继和端口映射。

### Android 双界面回归

保存常规 Debug 应用和仪器 APK，再用相同 SDK AAR 和示例目录构建第二套，在构建命令增加 `-Pmp.demo.p2pSender=true`。两套 APK 会写入相同的 Gradle 输出路径。第二套应用的包名为 `co.mp.demo.android.p2psender`，用独立的应用存储绑定另一账号。使用专用模拟器和 Iroh 回环 AAR 运行。

```sh
scripts/migrate/test-env.sh run -- scripts/test/android-im-probe.py --p2p-ui \
  --serial "$ANDROID_SERIAL" --test-binary "$P2P_PLATFORM_TEST_BINARY" \
  --demo-app-apk "$P2P_PRIMARY_APP_APK" --apk "$P2P_PRIMARY_TEST_APK" \
  --p2p-sender-app-apk "$P2P_SENDER_APP_APK" --p2p-sender-apk "$P2P_SENDER_TEST_APK"
```

### Android 与 iOS 跨模拟器 P2P

使用加装 Iroh 回环补丁的隔离 Android `p2psender` APK 和同样回环配置的 iOS Swift 探针。按 [iOS 探针说明](../ios/README.md#ios-模拟器-p2p-本机合同) 构建探针。使用本机两个已启动的模拟器，以及包含本步骤的 `im_platform_device_id_postgres_test` 测试二进制。

```bash
scripts/migrate/test-env.sh run -- scripts/test/android-ios-p2p-probe.py \
  --serial "$ANDROID_SERIAL" --ios-simulator "$IOS_SIMULATOR" \
  --app-apk "$P2P_SENDER_APP_APK" --test-apk "$P2P_SENDER_TEST_APK" \
  --ios-probe "$IOS_P2P_PROBE" --test-binary "$P2P_PLATFORM_TEST_BINARY" \
  --ndk-cc "$ANDROID_ARM64_NDK_CLANG" --aapt "$ANDROID_AAPT"
```

夹具仅转发模拟器之间的 UDP 数据报。证书认证、QUIC、消息回执和邮箱均经过真实 SDK 和本机服务。测试要求 `BOUND_ANDROID_IOS_P2P_PASS` 回执，核对两条不同的 1 KiB 消息、Android 上线后重复拉取、明确确认和 PostgreSQL 删除。运行结束后撤销临时端口映射及隔离 APK 安装。

两个界面分别发现并选中对端，各自通过直连发送一条不同的 1 KiB 密文。探针核对接收界面显示的对端、trace ID 和完整载荷。接收方退出后，另一界面刷新设备列表，再通过原连接提交离线密文。重新绑定的接收界面取回并确认后，探针在 Docker PostgreSQL 核对离线记录已删除。

双物理设备验收继续由 F7 12.2 跟踪。

### 跨模拟器中继验证

用 [中继夹具](../ios/README.md#ios-模拟器-p2p-本机合同) 构建两个 SDK。分别为回环采集代理和 Iroh Relay 0.98.0 选择两个空闲 TCP 端口。代理端口与编译时的 `MP_TEST_IROH_MOBILE_RELAY_PORT` 一致。上游中继用 `--dev --config-path` 启动，配置 `http_bind_addr` 为 `127.0.0.1:<上游端口>`、`enable_metrics = false`。

沿用跨模拟器命令中的 APK、探针和测试二进制。把 `--ndk-cc` 参数换为 `--relay-port <代理端口> --relay-upstream-port <上游端口>`。可选的 `--relay-capture-dir <新目录>` 保存经校验的中继到模拟器 WebSocket 字节流及 SHA-256 回执。程序核对双方仅公告指定的回环中继、两条 1 KiB 消息送达、离线邮箱同步和确认。捕获的 WebSocket 二进制帧通过完整性检查，且找不到合成载荷标记和应用 trace ID 后，输出 `BOUND_ANDROID_IOS_P2P_RELAY_PASS`。

## Android 桥身份回归（BD-03）

从同一仓库版本构建 Android ARM64 平台 SDK 与 Dimina 适配 AAR。运行器使用内置 WeUI 样例临时生成两个测试包，使用本机 mock-dist 提供单个有效启动票据，并通过 ADB 回环映射运行设备测试。测试读取两个 Dimina 容器的真实 appId。两端的 worker 调用同一条 `MPAuth.__hello` 请求，核对同票据的成功和 1302 回包。

```sh
scripts/test/android-bridge-probe.py --serial "$ANDROID_SERIAL" \
  --sample-dir "$DIMINA_SAMPLE_DIR" \
  --sdk-aar "$MP_ANDROID_SDK_AAR" \
  --adapter-aar "$MP_ANDROID_DIMINA_AAR"
```

该命令由两个 AAR 组装 Debug 测试 APK，选择测试账号隔离的设备。测试完成后移除本轮的 ADB 映射。 [Android BD-03 回执](../../../docs/gates/evidence/f7-local-android-bd03-c6246677/receipt.json)

## Android 桥耗时（BR-06）

使用同一实际 Android SDK 和 Dimina 适配 AAR。在隔离设备上执行以下本机脚本。

```sh
scripts/test/android-bridge-probe.py --scenario br06 --serial "$ANDROID_SERIAL" \
  --sample-dir "$DIMINA_SAMPLE_DIR" \
  --sdk-aar "$MP_ANDROID_SDK_AAR" \
  --adapter-aar "$MP_ANDROID_DIMINA_AAR"
```

Debug 探针在真实 `BaseApiHandler.handleAction` 和 `ExtCallback.onSuccess` 入口与返回处记录单调时钟。实际 Dimina worker 串行验证 32 次预热与 1,000 次握手。回执报告各窗口的 p50、p95、p99、最大值和所在的 Looper。验证要求所有成功回调在主 Looper 执行，两个窗口的 p99 均低于 1 ms。

## Android 桥订阅（BR-03）

使用同批 Android SDK 和 Dimina 适配 AAR，在隔离测试设备上执行以下命令。真实 worker 通过公开的 `wx.extOnBridge` 接收两条独立的账号订阅首帧，两次取消同一订阅。替换 Activity 后用新票据重复建立订阅，再关闭该票据，只剩仍有效的逻辑订阅收到 `end`。

```sh
scripts/test/android-bridge-probe.py --scenario br03 --serial "$ANDROID_SERIAL" \
  --sample-dir "$DIMINA_SAMPLE_DIR" \
  --sdk-aar "$MP_ANDROID_SDK_AAR" \
  --adapter-aar "$MP_ANDROID_DIMINA_AAR"
```

## Android 全量桥接目录（F7 7.5）

使用两套匹配的 Android AAR。全能力制品需要 `android,host,im,animation,p2p` 的 SDK 绑定，以及 Rust core 的 `media`、`store`。本机 HTTPS 合同还需要 Reqwest 的 `rustls-tls-native-roots`。缩减制品保留 host 和 IM，关闭 P2P。

```sh
scripts/test/android-bridge-probe.py --scenario catalog --serial "$ANDROID_SERIAL" \
  --sample-dir "$DIMINA_SAMPLE_DIR" \
  --sdk-aar "$MP_ANDROID_FULL_SDK_AAR" --adapter-aar "$MP_ANDROID_DIMINA_AAR"
scripts/test/android-bridge-probe.py --scenario catalog-feature --serial "$ANDROID_SERIAL" \
  --sample-dir "$DIMINA_SAMPLE_DIR" \
  --sdk-aar "$MP_ANDROID_REDUCED_SDK_AAR" --adapter-aar "$MP_ANDROID_DIMINA_AAR"
```

两条命令都执行 `:app:connectedCheck`，并校验 Gradle XML 记录中指定设备确实运行且通过目标测试。全能力矩阵覆盖 75 个一次性入口、6 条事件流、开发者授权与签名凭据交换。HTTPS 使用本次探针临时生成的 CA 和 `localhost` 证书。缩减矩阵验证已获批但未编译的模块返回 `9012 not_compiled`。同一全能力 AAR 可运行 `br06` 测量处理器和主线程回调。 [验收快照](../../../docs/handoff/TASK-SNAPSHOT-2026-12-03-f7-android-bridge-catalog.md)

## Android 启动准入（BR-08、BD-02）

在仓库根目录运行以下命令。运行器生成带独立 appId 的测试 ZIP，通过本机 mock-dist 提供清单与下载。真实 Dimina worker 从 `wx.getLaunchOptionsSync().query.__mpt` 读取票据，再执行 `MPAuth.__hello`。仪器测试还会重新启动现有容器并切换至两种下架响应。

启动用例会审计本轮进程的日志，仅输出统计值。通过时 `credential_lines=0`，同时可以看到两次宿主准入和 QuickJS DEBUG 日志。宿主演示会在 Debug 与 Release 打包时应用这项转换。 [插件接入](../../../sdk/platforms/android/dimina-launch-log-redaction/README.md)

```sh
scripts/test/android-bridge-probe.py --scenario launch --serial "$ANDROID_SERIAL" \
  --sample-dir "$DIMINA_SAMPLE_DIR" \
  --sdk-aar "$MP_ANDROID_SDK_AAR" \
  --adapter-aar "$MP_ANDROID_DIMINA_AAR"
```

把 `--scenario launch` 改为 `--scenario offline` 可单独验收无缓存离线启动。运行器会分配新的 appId 与 SDK 缓存目录，切断本机分发连接，再检查宿主回调的 9001 和 `launch_offline_no_cache`。仪器同时检查 Dimina 未打开 Activity，且设备上没有安装该应用包。 [设备回执](../../../docs/gates/evidence/f7-local-android-offline-device-89a5e1be/receipt.json)

## 真实下架及离线拒绝（E-HOST-02）

在本机 PostgreSQL、`mp-server` 和本机包服务中发布示例应用。使用独立测试库与设备。按发布夹具准备 `MP_TEST_BR11_DIST_ORIGIN`、`MP_TEST_BR11_CDN_ORIGIN`、`MP_TEST_BR11_SEED`、`MP_TEST_BR11_PSQL`、`MP_TEST_BR11_PG_SOCKET` 和 `MP_TEST_BR11_PG_PORT`。 [发布夹具](../web/README.md#清单令牌轮换与下架验收)

```sh
scripts/test/android-bridge-probe.py --scenario delisted --serial "$ANDROID_SERIAL" \
  --sample-dir "$DIMINA_SAMPLE_DIR" \
  --sdk-aar "$MP_ANDROID_SDK_AAR" \
  --adapter-aar "$MP_ANDROID_DIMINA_AAR"
```

仪器先通过真实清单下载应用，检查 worker 收到启动票据。运行器对该夹具应用执行下架，再断开测试转发连接。两次拒绝均应返回 9018，保留本地包且没有新容器。运行器检查拒绝期间没有清单或包请求，并在退出时恢复上架状态。 [设备回执](../../../docs/gates/evidence/f7-local-android-delisted-offline-a5883176/receipt.json)

## 发布启动遥测（E-HOST-01）

使用 `@dimina/compiler@1.3.3` 编译 `examples/host-demo/mini-program`，将产出的 `main/` 打成 ZIP 并发布到同一类型的本机夹具。运行上述命令时选用 `--scenario telemetry`。

仪器通过带桥上下文的启动入口核对规范 `pages/index`、票据、实际 Android 握手、发布版本和上报确认。运行器还会核对下载包摘要、实际签名事件批次，以及该发布版本在 PostgreSQL 收件箱和分析 outbox 中各新增 1 条记录。 [设备回执](../../../docs/gates/evidence/f7-local-android-published-telemetry-0bccd8b6/receipt.json)
