# F7 Android 宿主任务快照

## 2026-12-02 · 内置 Dimina 示例

- 需求是可离线打开的 Android 原生宿主，用于后续 F7 12.1 的宿主内 IM 验收。
- Android APK 装配 Dimina v1.8.0 AAR、WeUI 描述和 ZIP。宿主从描述读取应用 ID、入口路径与版本，并调用 Dimina 公开入口启动。
- AndroidX Test Runner 显式声明为仪器测试依赖。缺少这条依赖时，测试 APK 安装成功但仪器进程无法装载 Runner，无法执行断言。
- RED 在真实 API 34 ARM64 模拟器点击启动按钮，WeUI 正文断言失败。GREEN 在同一模拟器通过 ADB 执行同一用例，结果为 `OK (1 test)`。设备 Wi-Fi 与移动数据已关。
- `:app:connectedCheck` 的 Gradle 编排需要复验。离线缺少 UTP 依赖，下载依赖后设备因磁盘空间压力停机。后续继续 Android IM 界面及 Auth/Wire2 联调。

[启动和复验命令](../../examples/host-demo/android/README.md)

## 2026-12-02 · 宿主内 IM

- 接入 Android 平台 SDK AAR。宿主从应用私有文件加载本地身份，通过真实 launch check 确认授权，验票后绑定 AppSession。收发、回调、历史和发件箱回执均走强类型 SDK。
- Android 仪器测试使用两个应用私有测试配置，点击实际聊天控件并读取界面，服务端使用本机 PostgreSQL 17、Auth 和 WSS。在线双向收发两条，网关断网后恢复五条，最近五条历史序号相同，登出后界面清空。
- 内置示例和 IM 配置门禁的普通 Gradle connectedCheck 在新 API 34 ARM64 AVD 通过两项。旧 AVD 的 1 GiB 用户分区装载带原生 SDK 的 APK 时曾不足，新 AVD 的设备输出代替此前未完成的 Gradle 编排回执。
- F7 3.2 已通过。F7 12.1 的 Android 本机部分通过，物理双设备和四端验收待继续。

[双账号回归与人工运行方式](../../examples/host-demo/android/README.md#宿主私聊) · [验收回执](../gates/evidence/f7-local-android-host-im-6b195e17/receipt.json)

## 2026-12-02 · Android 平台壳

- 新增 `:mp-sdk-dimina` 独立适配模块，通过 Dimina v1.8.0 的公开 JVM 注册接口接入共享 SDK。Kotlin 核心和原生宿主应用保持原有构建方式。
- 一次性桥调用从 `BaseApiHandler` 取得真实 appId，工作进入单独执行器，结果交回 `Handler(mainLooper).post`。全局扩展回调缺少真实身份时拒绝调用。已验证可用模块过滤、旧版 AAR 安全回退、异步与失败回调。
- `:mp-sdk-dimina:test` 在 Debug 和 Release 各通过 8 项；`assembleRelease` 生成适配层 AAR。实体容器 BD-03、流式生命周期、全量错误码和 BR-06 实机取样继续跟踪。

[接入与复验命令](../../sdk/platforms/android/mp-sdk-dimina/README.md)

原生就绪 JSON 发布 `modules`，由 Rust 编译产物决定。`host` 和 `host,im` 两种本机 native feature 的合同各通过 2 项，原有 UniFFI 生成签名与错误枚举保持兼容。根 Android SDK 的 `:assembleRelease` 任务预演只运行根组件。7.1 的 Gradle 任务通过并已勾选。 [完整回执](../gates/evidence/f7-local-android-dimina-adapter-68b81cd3/receipt.json)

## 2026-12-02 · Android BD-03

- 新鲜 ARM64 SDK AAR 修复 JNI 导出名与 `co.mp.sdk` 包名不符。Dimina 适配器显式调度 Kotlin suspend 的恢复回调，设备初始化可完成。
- 本机 mock-dist 发票据。两个真实 Dimina v1.8.0 容器通过 `getMiniProgram().appId` 独立确认身份，两个 QuickJS worker 用同一票据和声明 appId 调用 `MPAuth.__hello`。A 收到合法握手，B 的失败回调收到 1302、请求号与 `ticket_mismatch`。A 的原票据仍有效。
- API 34 ARM64 仪器测试通过 1 项，适配器 Debug 与 Release 各通过 9 项。F7 7.2 已勾选。后续继续 Android 启动前置、流式桥与 BR-06。

[设备回执](../gates/evidence/f7-local-android-bd03-c6246677/receipt.json)

## 2026-12-02 · Android 启动准入

- `MpPlatform.startMiniProgram` 串行完成授权、Dimina 启动和下架操作，结果经 Android 主 Looper 交还。准入使用规范 appId 和 `MiniProgram.path` 注入的单次票据，清单 URL 由核心提供。
- API 34 ARM64 上的 BR-08、BD-02 仪器测试通过。实际下载的 QuickJS worker 读取票据并完成握手，同 appId 重开使用新票据。两种拒绝均返回 9018，分别保留和移除已安装包。
- Android Debug、Release 单测各 11 项通过。BD-03 复验通过 1 项，原 Android demo `connectedCheck` 通过 2 项。Dimina v1.8.0 的 DEBUG 日志脱敏及无缓存离线启动的 9001 透传仍需后续验收。

[设备回执](../gates/evidence/f7-local-android-launch-b9817d44/receipt.json) · [接入指南](../../sdk/platforms/android/mp-sdk-dimina/README.md#启动小程序)

## 2026-12-02 · Android 离线启动错误码

- 共享 UniFFI 新增带结构化错误的启动检查。Android 宿主可区分 9001 无可用离线授权、其他平台码和本地错误。旧启动接口继续使用平面错误。
- 本机原生 Rust 合同通过 4 项，实际 Swift UniFFI 验证 9001、无效输入和旧接口错误。Android Debug 与 Release 的 JVM 测试各 17 项通过，包含新生成绑定解码和宿主字段透传。
- 同版 ARM64 原生库和 Kotlin 绑定在 API 34 模拟器复验通过。无缓存启动返回 9001，Dimina 未创建 Activity，安装包未落盘。旧版 AAR 在相同用例返回 1000。Dimina 日志脱敏另行跟踪。

[本机回执](../gates/evidence/f7-local-android-launch-error-784821a3/receipt.json) · [设备回执](../gates/evidence/f7-local-android-offline-device-89a5e1be/receipt.json)

## 2026-12-02 · Android 启动日志脱敏

- 宿主应用 Gradle 插件仅转换 Dimina v1.8.0 的 `QuickJSEngine.publishFromJS` 中输出完整原始 JSON 的 DEBUG 调用及其拼接。该方法继续由 JNI 查找，原始消息继续经 `Handler.post` 派发。
- 本机 API 34 ARM64 上，BR-08 和 BD-02 通过。两次启动完成真实桥握手，完整凭据命中从 2 行降到 0，其他 QuickJS DEBUG 可见。普通 Android `connectedCheck` 通过 2 项。

[设备与打包回执](../gates/evidence/f7-local-android-launch-log-redaction-cd35cca5/receipt.json) · [宿主接入](../../sdk/platforms/android/dimina-launch-log-redaction/README.md)

## 2026-12-02 · Android 真实下架及离线拒绝

- API 34 ARM64 上以签名请求通过实际 `mp-server` 和隔离 PG17 登记、启动、下载包。已发布 worker 显示收到启动参数，包摘要经本机 CDN 转发器核对。
- 旧 Android 原生库在线返回 9018，断网返回 9001。Android Rust 标准文件锁返回 `Unsupported`。SDK 改用 Android `flock` 后写入加密快照，实际服务在线及断网均返回 9018。断网结果明确来自缓存。
- 两次拒绝期间无新增容器、清单或包请求，原包保留。日志审计命中凭据为零，夹具恢复原上架状态。Harmony 端 E-HOST-02 待验。

[设备回执](../gates/evidence/f7-local-android-delisted-offline-a5883176/receipt.json)

## 2026-12-02 · Android 发布启动与遥测

- `startMiniProgramWithBridgeContext` 在同一准入流程中附带规范 appId 和 Android 桥标识。原启动入口继续传递票据。共享演示页按各平台的一次性桥协议处理回调。
- API 34 ARM64 从本机实际分发下载种子发布包，确认 ZIP 摘要、规范 `pages/index` 和 worker 收到票据。实际桥返回版本 1000、场景 1001。启动事件经 `track` 和 `flush` 上报，隔离 PG17 收件箱、分析 outbox 各新增 1 条。
- 旧 SDK 已显示票据、握手和版本，但上报确认缺失、两表新增 0。新 SDK 的 E-HOST-02 与原 BR-08、BD-02 回归通过。Harmony 端 E-HOST-01 待验。

[设备回执](../gates/evidence/f7-local-android-published-telemetry-0bccd8b6/receipt.json)

## 2026-12-02 · Android 宿主 P2P

- 增加 opt-in 宿主界面，复用应用私有授权配置、设备签名和强类型 `AppSession.p2p()`。界面提供监听、发现、选择设备、直连回执、直连收件、设备邮箱同步与确认。关闭时解绑应用并释放原生监听。
- Android 与 iOS 演示采用同一套已加密数据的标准 Base64 输入。ARM64 P2P AAR、演示 APK 和仪器 APK 构建成功，4 项编码边界测试通过。普通 AAR 的绑定类清单仍无 `P2pClient`。
- API 34 模拟器阻断非回环 IPv4 和 IPv6 后运行本机 PG17 与 Wire2 夹具。P2P 界面入口和未绑定门禁通过，双端探针在返回首个监听回执前退出。探针已补充脱敏的阶段和异常类型。重新打包后继续定位，F7 12.2 保持待验收。
- 两次复验均复用校验过 SHA256 的主 APK。两个签名应用会话均通过真实 Wire2 完成 `discover()`，随后均在 `listen()` 返回 `SdkException.NetworkException`，测试库端点行数均为 0。
- 回环观测核对 `POST /oauth2/im:credentials` 四次 200 与 `GET /.well-known/jwks.json` 两次 200，仅记录路由、方法和状态。
- 同一失败 APK 的实际应用进程捕获两次缺少 Android Context 的原生 panic。演示绑定前调用已有 `MpAndroidRuntime.initialize` 后，复用同一 ARM64 AAR，在 API 34 和本机 PG17、Auth 与 Wire2 上完成证书监听、1 KiB 直连收发、两次设备事件及离线邮箱重放和确认。Android 仪器测试和服务端合同各通过 1 项。隔离模拟器与数据库已停止，物理双设备仍待验。

[操作和复验方式](../../examples/host-demo/android/README.md#宿主-p2p) · [本机回执](../gates/evidence/f7-local-android-p2p-b4819ed0/receipt.json)

主分支 `02b463c0` 重建 AAR 和 APK 后再次通过同一 API 34 本机合同。已安装 APK 摘要与测试前核对的产物一致，ARM64 SDK 条目与 AAR 一致，两个包通过管理路径扫描。Android 仪器与 PG17／Wire2 合同各通过 1 项，物理双设备待验。 [主分支产物回执](../gates/evidence/f7-local-android-p2p-final-apk-02b463c0/receipt.json)

## 2026-12-02 · Android BR-06 夹具

- 构建对照 APK 与启用计时的 Debug APK。DEX 检查核对对照组没有计时调用，计时组在 Dimina 原生 `handleAction` 和 `onSuccess` 各有一处采样。计时字段包含同步耗时及 Looper。
- 本机 JavaScript 校验 1,032 次连续成功回复和不同请求号。真实 API 34 worker 同样完成全部握手。前 32 次预热后，处理器的 1,000 项采样均在 `JSThread-1`，p99 为 0.262875 ms，主 Looper 的 1,000 项回调 p99 为 0.841667 ms。对照 APK 在缺少处理器样本的断言处失败。 [验收回执](../gates/evidence/f7-local-android-br06/receipt.json) [复验命令](../../examples/host-demo/android/README.md#android-桥耗时br-06)
