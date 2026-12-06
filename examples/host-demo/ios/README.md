# iOS 小程序、宿主私聊和 P2P 演示

「本地小程序」使用 DiminaKit 安装并启动示例包。「IM」对应 F7 12.1 的 iOS 阶段。应用获取启动票据，通过 `MpSdk.bindApp` 绑定宿主账号，再通过 `AppSession.im()` 连接真实网关。界面通过 `MPUpdate.watch` 显示连接状态，使用 SDK 历史和订阅按完整的 Wire2 会话序号合并消息。

## 本机构建

使用完整 Xcode、iOS 16 及以上模拟器或设备和 XcodeGen。使用同一 SDK 构建生成的 `MpSdk.swift` 和 `MpSdk.xcframework`，两个产物须同时提供 `host,im` 接口和原生 SQLite 存储。演示的 SwiftPM 包在生成的绑定模块中编译 SDK 的共享 Keychain 和原生媒体实现，并沿用 SDK 的 Lottie 4.3.4 依赖。

```sh
mkdir -p examples/host-demo/ios/Generated/Bindings
cp "$generated_swift/MpSdk.swift" examples/host-demo/ios/Generated/Bindings/
cp -R "$generated_native/MpSdk.xcframework" examples/host-demo/ios/Generated/
```

从官方 v1.8.0 标签取得 DiminaKit 源码，再按本地分发服务说明编译示例 ZIP。准备脚本校验 DiminaKit 源码包，复制同一标签的 JSSDK 资源，并为示例补齐原生安装需要的 `config.json`。脚本在 `Generated/` 装配该标签的 Dimina、WAMR 和 WasmBridge 核心 SwiftPM 目标、共享平台实现及示例 ZIP。 [DiminaKit v1.8.0](https://github.com/didi/dimina/releases/tag/v1.8.0) [编译示例小程序](../mock-dist/README.md)

```sh
dimina_archive="$demo_build/dimina-1.8.0.tar.gz"
curl -fL https://codeload.github.com/didi/dimina/tar.gz/refs/tags/v1.8.0 -o "$dimina_archive"
python3 examples/host-demo/ios/prepare_local_launch.py "$dimina_archive" "$demo_build/demo.zip"
xcodegen generate --spec examples/host-demo/ios/project.yml
open examples/host-demo/ios/MiniAppHostImDemo.xcodeproj
```

在「本地小程序」页选择「启动示例小程序」。它调用 DiminaKit 的本地安装入口，随后通过 `appWithConfig` 和 `DMPApp.launch` 渲染首页。演示直接从应用自带的 ZIP 启动。SwiftPM 首次解析依赖时会下载 DiminaKit 声明的依赖。

```sh
xcodebuild test -project examples/host-demo/ios/MiniAppHostImDemo.xcodeproj \
  -scheme MiniAppHostImDemo -destination "platform=iOS Simulator,id=$simulator_id" \
  -parallel-testing-enabled NO \
  -only-testing:MiniAppHostImDemoUITests/LocalMiniProgramLaunchTests/testLaunchSampleFromLocalPackage
```

运行 `MiniAppHostImDemo` scheme。使用已发布的演示小程序、iOS 宿主绑定和 `im.session` 授权。用应用的文件选择器导入仓库外的本机配置。

| JSON 字段 | 用途 |
| --- | --- |
| `app_id` | 演示小程序的发布引用 |
| `wire_app_ref` | Wire2 应用引用 |
| `base_url` | 本机分发和 Auth 来源，旧配置可继续使用 `origin` |
| `host_key`、`host_secret` | 本机宿主凭据 |
| `host_user_token` | 映射账号模式的短期宿主用户令牌 |
| `native_account` | 设为 `true` 时在宿主内注册或登录原生账号，可省略 `host_user_token` 和 `im_user_id` |
| `auth_issuer` | 分发和 Auth 分开部署时，填写本机 Auth 地址 |
| `device_id` | 本机演示设备号 |
| `signer_seed`、`noise_key` | 分别为 32 个字节组成的数组 |
| `im_user_id` | 映射账号配置兼容字段，以十进制字符串表示 |

演示通过 `ImClient.userId()` 读取 Wire2 确认的账号 ID，用于显示当前账号和组成私聊引用。原生账号模式下，有效票据返回 9011 时显示宿主登录表单。注册或登录成功后，宿主使用原票据绑定并连接 IM。首次需要 `im.session` 授权时，宿主展示签发方的应用及权限说明。拒绝后可重试。Auth 应为应用批准该范围并配置其 OAuth 客户端。`退出账号` 撤销设备账号并关闭宿主会话。

应用刷新记录保存在系统 Keychain。模拟器目标使用 `SimulatedKeychain.entitlements` 为演示或夹具的 Bundle ID 指定访问组。iOS 设备构建使用应用签名的默认访问组。

### 原生账号登录合同

使用当前 `host,im` 模拟器静态库和同批生成的 Swift 接口，在一次性目录准备测试项目。XCUITest 使用与演示相同的 SwiftUI 表单和绑定逻辑。

```sh
repo="$PWD"
work=$(mktemp -d)
mkdir -p "$work/App" "$work/UITests"
cp "$repo/examples/host-demo/ios/Sources/NativeAppBinding.swift" \
  "$repo/examples/host-demo/ios/Sources/NativeAccountPrompt.swift" \
  "$repo/sdk/platforms/ios/Sources/MpSdk/KeychainSecureStorage.swift" \
  "$repo/examples/host-demo/ios/Tests/Fixtures/NativeAccountFixtureApp.swift" "$work/App/"
cp "$repo/examples/host-demo/ios/Tests/Fixtures/NativeAccountUITests.swift" "$work/UITests/"
cp "$repo/examples/host-demo/ios/Tests/Fixtures/native-account-ui.yml" "$work/project.yml"
cp "$repo/examples/host-demo/ios/SimulatedKeychain.entitlements" "$work/"
ln -s "$generated_swift" "$work/Bindings"
ln -s "$generated_native/libmp_sdk_ffi.a" "$work/libmp_sdk_ffi.a"
(cd "$work" && xcodegen generate)
xcodebuild build-for-testing -project "$work/NativeAccountFixture.xcodeproj" \
  -scheme NativeAccountFixture -destination "platform=iOS Simulator,id=$simulator_id" \
  -derivedDataPath "$work/derived" -parallel-testing-enabled NO
```

将生成的 `.xctestrun` 路径与隔离模拟器 ID 传给本地真实账号合同。模拟器使用英文系统界面，便于测试识别系统的保存密码提示。合同通过回环交接配置和实际投递的验证码，并在本地 PostgreSQL 核对登录及退出结果。

```sh
MP_TEST_NATIVE_IOS_XCTESTRUN="$xctestrun" MP_TEST_NATIVE_IOS_SIMULATOR="$simulator_id" \
scripts/migrate/test-env.sh run -- cargo test --offline --locked -p mp-server \
  --no-default-features --features miniapp-sdk-oauth,miniapp-distribution,redis-cache \
  --test manifest_token_repository_postgres_contract_test \
  native_account_live::should_complete_live_native_account_in_ios_sheet -- --ignored --exact
```

使用同一份模拟器构建可追加本地 Wire2 联调。先按任务快照构建独立网关，在同一命令中增加 `im` feature、设置 `MP_TEST_NATIVE_IM_GATEWAY_BIN` 为网关的绝对路径，并选择 `native_account_live::wire2::should_exchange_wire2_messages_after_ios_native_account_login`。合同用真实通知 worker 投递注册验证码，驱动口令登录、授权拒绝及重试，随后核对双向消息及退出后的授权状态。 [任务快照和完整命令](../../../docs/handoff/TASK-SNAPSHOT-2026-12-03-f6-ios-native-wire2.md)

## 私聊验证

1. 两端分别导入演示配置，等待连接状态变为「在线」。
2. 各自输入对方的账号 ID，打开会话并发送消息。收件方应在消息列表收到对应提交记录。
3. 一端断开连接，另一端连续发送。重新连接后核对补齐顺序，再读取历史并检查列表去重。
4. 点击「关闭宿主会话」，验证连接状态和消息清空。

会话 ID 的本地检查可在 macOS 执行。

```sh
swiftc examples/host-demo/ios/Sources/PrivateConversation.swift \
  examples/host-demo/ios/Tests/PrivateConversationTests.swift -o /tmp/mp-private-conversation-tests
/tmp/mp-private-conversation-tests
```

要复验演示适配器，请按 SDK 私聊合同生成 Swift 源文件和静态库。将合同构建命令的 Swift 探针源替换为以下三个源文件，再运行演示专用合同。

```text
examples/host-demo/ios/Sources/UUIDv7.swift
examples/host-demo/ios/Sources/HostImSession.swift
examples/host-demo/ios/Tests/HostImDemoProbe.swift
```

```sh
MP_TEST_F7_IM_SWIFT_DEMO="$probe_dir/ImPlatformProbe" \
  cargo test --locked -p mp-server --features im \
  --test im_platform_device_id_postgres_test \
  -- --exact should_reconnect_bound_swift_host_demo_im_over_wss --ignored --nocapture
```

复验会通过适配器绑定两份真实宿主授权，验证双向收发、断线后的五条消息补齐、历史位置以及退出后旧会话失效。就绪订阅的桥请求 ID 和发件箱消息 ID 均使用 UUIDv7。 [Swift 私聊实库合同](../../../docs/detailed-design/sdk/bindings.md#swift-私聊实库合同)

模拟器合同使用 iOS Simulator 同批 Swift 和库链接探针。通过一个本地可执行脚本转交标准输入输出，并从测试进程转交临时证书路径。

```sh
export SIMCTL_CHILD_SSL_CERT_FILE="$SSL_CERT_FILE"
exec xcrun simctl spawn "$simulator_id" "$simulator_probe" "$@"
```

将该脚本路径传给 `MP_TEST_F7_IM_SWIFT_DEMO`。合同通过标准输入发送临时授权材料，模拟器探针只输出动作回执。

## P2P 发现、直连与离线邮箱

使用同批生成的 Swift 绑定和带 `host,im,p2p-iroh,bundled-sqlite,client-storage-sqlite,rustls-tls` 的 iOS 切片。构建同一 scheme 时传入 `MP_HOST_P2P_CONDITION=MP_HOST_P2P`，应用会显示「P2P」页。SwiftPM 会同时链接 iOS 网络枚举所需的 `Network.framework`。本机已有构建使用 iOS Simulator 27.2 的同批产物。按目标最低系统版本准备对应的原生库。宿主配置字段沿用上表。选择已开启 P2P 且具备 `p2p` 和 `im.session` 授权的发布应用，然后在两个独立会话中分别导入对应宿主、账号和设备的配置。

1. 两端选择「监听或续期」。登记后在发送端点击「发现在线设备」，选中对端设备连接。
2. 输入预先准备好的标准 Base64 密文并发送。接收端点击「接收直连数据」，核对双方的追踪 ID 与完整字节。展开消息可以复制密文的标准 Base64。
3. 保持发送端的当前目标，关闭接收端宿主会话并等该端的在线登记到期。发送端再次发送，界面显示「已存入对方邮箱」。使用同一接收设备重新绑定，分别点击「同步邮箱」和「确认处理」，再次同步时应为空。
4. 关闭宿主会话会释放演示的 SDK、启动票据和监听状态。

输入格式和 Android 演示一致。它接收经过 Base64 标准字母表编码的 1 至 65536 字节不透明密文，保留必要的 `=` 填充，允许框外粘贴空白。应用直接通过 typed `AppSession.p2p()` 发送解码后的字节。邮箱同步只读取，用户确认时才调用批次的确认 API。

负载格式合同可在 macOS 独立运行。

```sh
swiftc examples/host-demo/ios/Sources/HostP2pPayload.swift \
  examples/host-demo/ios/Tests/HostP2pPayloadTests.swift -o "$demo_build/p2p-payload-tests"
"$demo_build/p2p-payload-tests"
```

复验宿主适配器时，用同样特性的 macOS 原生库及绑定构建 `Tests/HostP2pDemoProbe.swift`。它和 SwiftUI 页面使用同一份会话及负载实现，并遵循现有的 SDK P2P 标准输入输出合同。

```sh
swiftc -D MP_HOST_P2P -I "$generated_swift" -L "$generated_native" \
  -lmp_sdk_ffi -Xlinker -rpath -Xlinker "$generated_native" \
  "$generated_swift/MpSdk.swift" \
  sdk/platforms/ios/Sources/MpSdk/KeychainSecureStorage.swift \
  examples/host-demo/ios/Sources/{HostDemoConfiguration,HostP2pPayload,HostP2pSession}.swift \
  examples/host-demo/ios/Tests/HostP2pDemoProbe.swift -o "$demo_build/p2p-demo-probe"
```

从 Cargo 目录复制 dylib 后，先检查临时探针加载的库路径。Cargo 的 dylib 可能内嵌原构建目录绝对路径。把探针重定位到本次保留的原生库副本，以免后续构建覆盖验收依赖。

```sh
sdk_install_name=$(otool -D "$generated_native/libmp_sdk_ffi.dylib" | sed -n '2p')
if [ "$sdk_install_name" != '@rpath/libmp_sdk_ffi.dylib' ]; then
  install_name_tool -change "$sdk_install_name" '@rpath/libmp_sdk_ffi.dylib' "$demo_build/p2p-demo-probe"
  codesign --force --sign - "$demo_build/p2p-demo-probe"
fi
otool -L "$demo_build/p2p-demo-probe"
```

运行 `im_platform_device_id_postgres_test` 的 `should_register_a_certified_p2p_endpoint_from_the_bound_sdk`，通过 `MP_TEST_F6_P2P_LISTENER` 传入上面的探针路径，服务依赖使用一次性本机 PostgreSQL 17、Redis 和 NATS。合同经真实 Auth、分发和 Wire2 WSS 启动两个独立 Swift 进程，核对 1 KiB 直连数据、设备离线时 PostgreSQL 邮箱入库、重启收件后的同步重放与显式确认。构建探针使用的 UniFFI 生成目录需含 `module.modulemap`，由同批生成的 `MpSdkFFI.modulemap` 复制得到。执行要求仅走回环时，将带网络隔离的脚本路径提供给 `MP_TEST_F6_P2P_LISTENER`，由它启动探针。

### iOS 模拟器 P2P 本机合同

为本机传输合同准备一次性源码工作树。在该工作树应用 [回环传输补丁](Tests/Fixtures/iroh-loopback-simulator.patch)，再用上面的特性构建 `aarch64-apple-ios-sim` 静态库与匹配的 Swift 绑定。夹具仍使用原生 Iroh、证书握手和现有 `HostP2pSession`。Iroh 仅绑定 `127.0.0.1`，关闭外部地址发现、中继和端口映射。发布包使用原有网络配置。

按上面的 Swift 探针源文件列表，改用 `xcrun --sdk iphonesimulator swiftc`，提供与原生库对应的 `-target arm64-apple-ios27.2-simulator` 和静态归档路径。链接 `CoreFoundation`、`Security`、`SystemConfiguration`、`Network` 以及 `-lz -lbz2 -liconv -lresolv -lc++`。将以下脚本作为 `MP_TEST_F6_P2P_LISTENER` 运行同一个 PostgreSQL 合同。

```sh
#!/bin/sh
set -eu
export SIMCTL_CHILD_SSL_CERT_FILE="${SSL_CERT_FILE:?missing fixture public certificate}"
exec xcrun simctl spawn "$MP_F7_IOS_P2P_SIMULATOR" "$MP_F7_IOS_P2P_PROBE" "$@"
```

`MP_F7_IOS_P2P_SIMULATOR` 为专用模拟器 ID，`MP_F7_IOS_P2P_PROBE` 指向上述原生测试可执行文件。两个宿主进程使用同一个模拟器和独立的设备身份，短期授权由合同经标准输入交接。

命令行探针把短期授权保存在进程内。通过 Xcode 构建的演示应用仍使用自己的 Keychain。Android 与 iOS 跨模拟器验收也可以使用同一个 Swift 探针。 [跨模拟器运行方法](../android/README.md#android-与-ios-跨模拟器-p2p)

测试中继时，在新的临时工作树使用 [中继传输补丁](Tests/Fixtures/iroh-relay-simulator.patch)，并在构建两个 SDK 之前设置同一个 `MP_TEST_IROH_MOBILE_RELAY_PORT`。补丁仅注册该回环中继地址。沿用同一 Swift 探针和 Android 演示测试 APK 的构建步骤。 [中继运行方法](../android/README.md#跨模拟器中继验证)

另用发布版 SDK 切片构建 `MiniAppHostImDemo`，设置 `MP_HOST_P2P_CONDITION=MP_HOST_P2P`。选择 `MiniAppHostImDemoUITests/LocalP2PEntryTests`，验证 P2P 页打开系统文件选择器并在取消后回到宿主。

### iOS 双界面 P2P 合同

使用专用模拟器和上面生成的 Iroh 回环 SDK。在同一次构建中生成两个应用 ID 和网络测试包。两个 App 分别使用自己的 Keychain 和文件容器。

```sh
xcodebuild build-for-testing -project examples/host-demo/ios/MiniAppHostImDemo.xcodeproj \
  -scheme MiniAppHostP2pDemo -destination "platform=iOS Simulator,id=$simulator_id" \
  -derivedDataPath "$demo_build/ios-p2p-ui" -parallel-testing-enabled NO \
  MP_HOST_P2P_CONDITION=MP_HOST_P2P MP_HOST_IM_TEST_CONDITION=MP_HOST_IM_UI_TEST

MP_F7_IOS_SIMULATOR="$simulator_id" MP_F7_IOS_XCTESTRUN="$xctestrun" \
MP_F7_IOS_P2P_SENDER_APP="$sender_app" MP_F7_IOS_BACKEND="$p2p_platform_test_binary" \
MP_F7_IOS_TEST_LOG="$demo_build/p2p-ui.log" MP_F7_IOS_RESULT="$demo_build/p2p-ui.xcresult" \
scripts/migrate/test-env.sh run -- examples/host-demo/ios/NetworkUITests/p2p_fixture.py --run
```

`xctestrun` 与 `sender_app` 分别指向上述构建生成的 `.xctestrun` 和 `MiniAppHostP2pSender.app`。单个 XCUITest 切换两个已授权的界面，操作发现、连接、双向发送和离线邮箱确认。凭据通过一次性回环地址交接。测试记录只保留 UI 观察结果和服务端合同回执。

## 模拟器界面收发合同

界面合同将签名的 iOS 应用和一个独立 Swift 模拟器进程用作两个宿主账号。先按前述方式准备签名的模拟器探针和小程序资源，再构建界面测试。下面的编译条件仅供这个测试方式使用。

```sh
xcodebuild build-for-testing -project examples/host-demo/ios/MiniAppHostImDemo.xcodeproj \
  -scheme MiniAppHostImNetworkDemo -destination "platform=iOS Simulator,id=$simulator_id" \
  -derivedDataPath "$demo_build/ios-test" MP_HOST_IM_TEST_CONDITION=MP_HOST_IM_UI_TEST
```

启动模拟器和回环 PostgreSQL。给本地测试脚本提供现有的 Rust 合同产物、调用模拟器探针的脚本和 Xcode 生成的测试运行配置。

```sh
TEST_DATABASE_URL="$local_postgres_url" \
MP_F7_IOS_BACKEND="$im_platform_contract_executable" \
MP_F7_IOS_NATIVE_PEER="$simulator_probe_runner" \
MP_F7_IOS_SIMULATOR="$simulator_id" \
MP_F7_IOS_XCTESTRUN="$network_xctestrun" \
MP_F7_IOS_RESULT="$demo_build/im-ui.xcresult" \
MP_F7_IOS_TEST_LOG="$demo_build/im-ui.log" \
python3 examples/host-demo/ios/NetworkUITests/fixture.py --run
```

脚本先让 XCUITest 打开 IM 页，再运行 Rust 的 `should_reconnect_bound_swift_host_demo_im_over_wss` 合同。设备凭据经一次性回环地址在内存交接，使用 `Cache-Control: no-store`。应用的测试状态保存在独立临时目录，关闭宿主会话时清理。该合同检查界面收到在线消息、从输入框发回在线消息，并在另一账号断线时提交五条消息。对端重连后核对历史位置和退出后旧句柄失效。服务端按租户、宿主和会话读取 PostgreSQL 的消息位置，确认两条在线消息和五条补齐消息都与 SDK 一致。

要让这一 iOS 界面与 Android 演示收发，可使用 Android 运行器的 `--with-ios-ui` 选项。保留上面的 iOS 测试包、模拟器和 Swift 探针配置。 [Android 与 iOS 跨端运行命令](../android/README.md#android-与-ios-跨端界面)

### 系统通知打开私聊

在已绑定的 IM 页选择「启用系统通知」，并在系统弹窗中允许通知。演示进入后台时暂停 Wire2。点击普通私聊通知会切换到 IM 页，通过已绑定的账号重连。待 SDK 完成差量同步后，演示解析 `conv_…` 引用并读取对应会话的历史。冷启动后需要先导入匹配的宿主配置，演示随后处理待打开的通知。 [Apple 通知点击回调](https://developer.apple.com/documentation/usernotifications/unusernotificationcenterdelegate)

运行上述本机界面合同的通知阶段时，将最后一行切换为 `python3 examples/host-demo/ios/NetworkUITests/fixture.py --run-with-push`。脚本从本机 PostgreSQL 取得真实私聊引用，用 `simctl push` 注入系统通知。这个模式可以检查 SpringBoard 通知点击及后续业务链路。

真机需要为 `co.mp.demo.host-im` 开启 Push Notifications capability，并使用包含对应 `aps-environment` 的签名配置。构建时设置 `MP_HOST_APNS_ENTITLEMENTS=PushNotifications.entitlements`。使用开发配置时设置 `MP_HOST_APNS_ENVIRONMENT=development`，SDK 登记 `apns_sandbox`。生产签名配置使用 `MP_HOST_APNS_ENVIRONMENT=production` 与 `MP_HOST_APNS_CONDITION=MP_HOST_APNS_PRODUCTION`，SDK 登记 `apns`。宿主的服务端 APNs 凭据须与环境和 Bundle ID 匹配。 [Apple APNs 注册](https://developer.apple.com/documentation/usernotifications/registering-your-app-with-apns)

## iOS SDK 冷启动与主线程基线

复用网络界面测试构建、隔离模拟器及本机 PostgreSQL。每次运行创建新应用进程和独立 SDK 目录，测量首次 SDK 构建及 20 轮签名启动、应用绑定和 SQLite 写后读。

```sh
TEST_DATABASE_URL="$local_postgres_url" MP_F7_IOS_BACKEND="$im_platform_contract_executable" \
MP_F7_IOS_SIMULATOR="$simulator_id" MP_F7_IOS_XCTESTRUN="$network_xctestrun" \
MP_F7_IOS_RESULT="$demo_build/sdk-perf.xcresult" MP_F7_IOS_TEST_LOG="$demo_build/sdk-perf.log" \
python3 examples/host-demo/ios/NetworkUITests/fixture.py --run-sdk-perf
```

回执 `IOS_SDK_PERF_RECEIPT` 分别记录冷启动总时间和两段操作期间的主 RunLoop 活跃片段。16 ms 门禁检查最长活跃片段。`Cold SDK Build` 与 `Signed Bind and Store` 两个 signpost 区间包含 SDK 异步等待时间，可用于 Instruments 对照。也可在测试前用模拟器统一日志采集。

```sh
xcrun simctl spawn "$simulator_id" log stream --style ndjson --level debug --signpost \
  --predicate 'subsystem == "co.mp.host-demo" AND category == "sdk-performance"'
```

本机采样汇总见 [移动 SDK 性能基线](../../../sdk/perf-baseline.json)。

## Dimina 发布启动与一次性桥合同

`MiniAppHostBridgeDemo` 通过实际 Dimina 小程序调用 `MPAuth.__hello`。界面验证 SDK 握手、App 声明和票据不匹配的结构化错误，以及完整参数经过 `DMPMap` 后的命名格式错误。构建需使用包含 `bridgeInvokeWithDetails` 的同批 Swift 与原生库。当前 iOS 全局桥提供一次性请求，订阅需要携带容器或票据的入口。

```sh
xcodebuild build-for-testing -project examples/host-demo/ios/MiniAppHostImDemo.xcodeproj \
  -scheme MiniAppHostBridgeDemo -destination "platform=iOS Simulator,id=$simulator_id" \
  -derivedDataPath "$demo_build/ios-bridge" MP_HOST_BRIDGE_TEST_CONDITION=MP_HOST_BRIDGE_UI_TEST

python3 examples/host-demo/ios/BridgeUITests/run_local.py \
  --xctestrun "$bridge_xctestrun" --simulator "$simulator_id" \
  --native-package "$demo_build/demo.zip" --web-assets "$demo_build/web" \
  --result "$demo_build/ios-bridge.xcresult"
```

运行脚本在回环地址启动分发夹具。XCTest 配置仅交接该地址。应用先清掉示例包，再以发布别名调用 `MpPlatform.startMiniProgram`，由 DiminaKit 获取清单并下载原生包。XCUITest 读取页面确认收到启动票据，经胶囊返回宿主触发票据清理，并在夹具切换 `keep` 和 `uninstall` 后检查 9018 与安装包状态。DiminaKit v1.8.0 要求清单含非空的 `path`，回环夹具根据 iOS 设备登记返回示例发布包的入口。 [iOS 发布启动回执](../../../docs/gates/evidence/f7-local-ios-published-launch/receipt.json)


### iOS 桥耗时 BR-06

按本地分发服务说明，用当前示例源重新生成 ZIP 和 Web 资源。构建 `MiniAppHostBridgeDemo` 时使用 Release，并同时启用 XCTest 入口和计时探针。禁用两个测试编译条件后，正式宿主产物没有计时代码。

```sh
xcodebuild build-for-testing -configuration Release \
  -project examples/host-demo/ios/MiniAppHostImDemo.xcodeproj -scheme MiniAppHostBridgeDemo \
  -destination "platform=iOS Simulator,id=$simulator_id" \
  -derivedDataPath "$demo_build/ios-bridge" \
  'MP_HOST_BRIDGE_TEST_CONDITION=MP_HOST_BRIDGE_UI_TEST MP_HOST_BRIDGE_PERF_TEST'

python3 examples/host-demo/ios/BridgeUITests/run_local.py --performance \
  --xctestrun "$bridge_xctestrun" --simulator "$simulator_id" \
  --native-package "$demo_build/demo.zip" --web-assets "$demo_build/web" \
  --result "$demo_build/ios-br06.xcresult"
```

Dimina JavaScriptCore 小程序先预热 32 次，再逐次调用 `MPAuth.__hello` 1,000 次，每次取得成功后才发起后续请求。XCTest 验证已注册处理器的同步派发及主线程回调的样本数和 p99，结果以 `BR06_IOS` 输出。 [基线](../../../perf/baseline/sdk-bridge-br06.md#ios-simulator)

### 启动订阅和旧路由隔离

使用同一个 `MiniAppHostBridgeDemo` 测试产物和本机编译的示例包运行订阅场景。

```sh
python3 examples/host-demo/ios/BridgeUITests/run_local.py --streams \
  --xctestrun "$bridge_xctestrun" --simulator "$simulator_id" \
  --native-package "$demo_build/demo.zip" --web-assets "$demo_build/web" \
  --result "$demo_build/ios-bridge-streams.xcresult"
```

真实 Dimina worker 在同一个回调上核对两个 `MPAuth` 订阅的首帧及取消。关闭后重开验证新路由收包，旧路由和未携带启动标识的 `onEvent` 均收不到事件。

### iOS 全量桥接目录（F7 8.3）

用 `MiniAppHostBridgeDemo` 分别构建全能力与关闭 P2P 的 Release XCTest。全能力 SDK 启用 `host,im,animation,p2p,bundled-sqlite,client-storage-sqlite,rustls-tls` 和 Rust core 的 `media,store`。本机 HTTPS 夹具使用 `reqwest/rustls-tls-native-roots` 和一次性的 `localhost` 证书。两个测试产物均使用各自生成且与原生库匹配的 Swift 绑定。

```sh
python3 examples/host-demo/ios/BridgeUITests/run_local.py --catalog full \
  --xctestrun "$full_xctestrun" --simulator "$simulator_id" \
  --native-package "$demo_build/demo.zip" --web-assets "$demo_build/web" \
  --catalog-ca "$catalog_ca" --developer-key "$localhost_key" --developer-cert "$localhost_cert" \
  --result "$demo_build/ios-catalog-full.xcresult"
python3 examples/host-demo/ios/BridgeUITests/run_local.py --catalog reduced \
  --xctestrun "$reduced_xctestrun" --simulator "$simulator_id" \
  --native-package "$demo_build/demo.zip" --web-assets "$demo_build/web" \
  --result "$demo_build/ios-catalog-reduced.xcresult"
```

`catalog_ca` 是签发 `localhost_cert` 的临时根证书，叶证书包含 `DNS:localhost`，`localhost_key` 是对应的私钥。运行器仅向测试宿主进程注入该根证书。它使用 Android 的同一个 worker 脚本和 `sdk/tests/bridge-fixtures/catalog.json`。Swift 绑定核对监听注册拒绝、批准域名的 HTTPS、Wire2 凭据交换与队列溢出恢复。缩减制品独立核对 `9012 not_compiled`。

### 真实清单令牌轮换 BR-11

使用本机 `mp-server`、隔离 PostgreSQL `mp_platform` 库和本机包地址。按 [Web 发布夹具](../web/README.md#清单令牌轮换与下架验收) 发布同一份编译后的示例 ZIP。iOS 需要包含发布包入口的非空清单 `path`。

使用上面的 `MiniAppHostBridgeDemo` 构建命令并加 `-configuration Release`，保留 `MP_HOST_BRIDGE_TEST_CONDITION=MP_HOST_BRIDGE_UI_TEST`。Release 配置关闭 DiminaKit 的调试诊断，签名宿主配置通过一次性回环地址在内存交接。

```sh
MP_TEST_BR11_DIST_ORIGIN="$dist_origin" MP_TEST_BR11_SEED="$demo_host_credentials" \
MP_TEST_BR11_PSQL="$(command -v psql)" MP_TEST_BR11_PG_SOCKET="$fixture_socket_dir" \
MP_TEST_BR11_PG_PORT="$fixture_pg_port" \
python3 examples/host-demo/ios/BridgeUITests/run_rotation.py \
  --xctestrun "$release_bridge_xctestrun" --simulator "$simulator_id" \
  --result "$demo_build/ios-manifest-rotation.xcresult"
```

本机转发器只修改当次登记令牌的测试到期时间，并对第一次签名轮换返回临时 503。两次 XCUITest 启动通过同一个 Swift SDK 和 DiminaKit 请求真实清单。随后转发器重新请求实际使用的新旧 URL，核对 `mt`、`lang`、发布版本和包摘要。测试夹具数据库会保留当次生成的两条令牌记录。 [iOS BR-11 回执](../../../docs/gates/evidence/f7-local-ios-manifest-rotation/receipt.json)


### 真实下架及离线拒绝 E-HOST-02

使用同一份 Release 构建和一次性分发库。给 `run_rotation.py` 命令加 `--scenario delisted`，并选用新的 `--result` 路径。

XCUITest 先打开线上发布包，再调用本机转发器将该应用改为下架。等待分发快照刷新后，真实服务返回 `delisted/keep`，宿主显示 9018。随后转发器在 TCP 层断开 SDK 的分发请求，XCUITest 再验收同样的拒绝提示和宿主界面。转发器核对两次拒绝期间均无清单请求，并在退出时恢复夹具的上架状态。 [iOS E-HOST-02 回执](../../../docs/gates/evidence/f7-local-ios-delisted-offline/receipt.json)


### 真实发布与启动事件 E-HOST-01

使用带 `MPUpdate.track` 和 `MPUpdate.flush` 的同批生成 Swift 绑定和原生库。构建使用 `host,im,bundled-sqlite,client-storage-sqlite,rustls-tls` 特性和 iOS 模拟器切片。按 [示例编译步骤](../mock-dist/README.md#准备运行资源) 重建本节的 `mini-program`，用与种子 `config.json` 对应的别名命名 ZIP，再按 [真实分发夹具步骤](../web/README.md#清单令牌轮换与下架验收) 发布该 ZIP。

复用真实清单轮换的本机环境和 Release 构建。给 `run_rotation.py` 命令加 `--scenario telemetry`，为 `--result` 选择新路径。宿主向启动参数传入验收开关。发布包的逻辑线程完成 `MPAuth.__hello` 和 `MPUpdate.getLaunchInfo` 后，经 `track` 持久入队一条启动事件，再由 `flush` 发送。测试读取页面的版本和上报回执，转发器独立核对包摘要、分发签名批次回执以及 PostgreSQL 的 inbox 与 analytics outbox 增量。 [iOS E-HOST-01 回执](../../../docs/gates/evidence/f7-local-ios-published-telemetry/receipt.json)

## 当前验证

- 使用 Xcode 27.2 和配套 `host,im` ARM64 切片构建 SwiftPM 绑定及应用。应用已安装到 iOS 27.2 模拟器，实际显示配置导入入口。
- 同一模拟器内的两个进程借助该切片通过本机 PostgreSQL 17、Auth、Wire2 WSS 完成双向收发、离线补齐、历史核对和退出后旧句柄失效验证。 [模拟器回执](../../../docs/gates/evidence/f7-local-ios-host-im/receipt.json)
- F7 3.3 的 XCUITest 在 iOS 27.2 模拟器点击启动并读到「示例小程序首页」，1 项通过。 [本地包启动回执](../../../docs/gates/evidence/f7-local-ios-dimina/receipt.json) [首页截图](../../../docs/gates/evidence/f7-local-ios-dimina/sample-home.png)
- XCUITest 用绑定的 iOS 聊天界面与独立模拟器 SDK 对端互发两条在线消息。界面在对端断线时提交五条，重连后对端核对补齐和历史，关闭宿主会话后回到配置导入。双可视界面和物理设备联调待验。 [界面收发回执](../../../docs/gates/evidence/f7-local-ios-host-im-ui/receipt.json)
