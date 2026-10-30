# Spec Delta

## Purpose

定义 `mp-sdk-core` 面向 Kotlin、Swift、Dart 与 Web 的绑定契约：统一导出面、按 feature 过滤的 UDL、线程与回调规则、单一错误类型、控制台 wasm 分包、产物体积预算与版本发布规则（Harmony 绑定由 f7 负责）。

## ADDED Requirements

### Requirement: 各绑定导出统一的入口面
Kotlin、Swift、Dart 与 Web 宿主绑定 SHALL 导出 `MpSdkBuilder`（含 `build`）、`MpSdk`（`bind_app`、`unbind_app`、`update_host_user_token`、`on_host_logout`、`prepare_launch`、`verify_launch_ticket`、`readiness`、`shutdown`、`bridge_invoke`、`bridge_subscribe`）与 `AppSession`；上游 `SdkClient`、`AuthManager`、`create_client`、`verify_plugin_package_json` MUST NOT 出现在任何导出中。

#### Scenario: 生成的 Kotlin 接口
- **WHEN** 由 `api.udl` 生成 Kotlin 绑定
- **THEN** 包 `co.mp.sdk` 中存在 `MpSdk.bridgeInvoke`、`MpSdk.prepareLaunch` 与 `AppSession`，不存在 `SdkClient`

#### Scenario: Web 宿主导出
- **WHEN** 在浏览器加载 `@mp/sdk-wasm` 宿主构建
- **THEN** `MpSdk.create`、`bridgeInvoke`、`bridgeSubscribe`、`prepareLaunch`、`verifyLaunchTicket`、`readiness`、`shutdown` 均为可调用函数

### Requirement: UDL 按 feature 过滤导出
`udl_filter` SHALL 支持通用标记 `// @feature(<name>) begin/end`，可过滤名为 `im`、`im-group`、`p2p`、`animation`、`e2ee`；标记 MUST 成对且不可嵌套，否则生成失败；`management*` MUST 永不出现在 UDL 中。

#### Scenario: 关闭 im 时无 IM 接口
- **WHEN** 不启用 `im` 生成绑定
- **THEN** 生成的 UDL 与 Kotlin / Swift 代码中不含 `ImClient`

#### Scenario: 标记不成对
- **WHEN** UDL 中存在 `// @feature(p2p) begin` 而无对应 `end`
- **THEN** 构建失败并指出未闭合标记

#### Scenario: 管理面不进 UDL
- **WHEN** 在全部 feature 组合下生成 UDL
- **THEN** 结果中不含 `management` 字样的接口

### Requirement: 绑定层异步导出且回调切回平台主线程
所有可能等待网络或 IO 的导出 SHALL 以平台原生异步形式暴露（Kotlin `suspend`、Swift `async`、Dart 端口回调、JS Promise）；SDK 在运行时线程触发监听器，平台壳 SHALL 负责切换到主线程（Kotlin `Dispatchers.Main`、Swift `MainActor`）；`Subscription.cancel` MUST 幂等且可在任意线程调用。

#### Scenario: Kotlin 挂起函数
- **WHEN** 检查生成的 Kotlin `MpSdkBuilder.build` 与 `MpSdk.bindApp`
- **THEN** 两者均为 `suspend fun`

#### Scenario: 重复取消订阅
- **WHEN** 在后台线程对同一订阅连续调用两次 `cancel`
- **THEN** 不抛异常，监听器不再收到事件

### Requirement: 绑定只暴露单一错误类型
所有绑定 SHALL 以单一错误类型 `SdkError` 抛出，携带 `code`、`error_key`、`request_id`、`retryable`、`details_json`；上游按变体区分的错误枚举 MUST NOT 出现在导出中。

#### Scenario: Swift 捕获错误
- **WHEN** Swift 调用 `bindApp` 而服务端返回 1206
- **THEN** 捕获到 `SdkError`，其 `code == 1206`、`errorKey == "error.user.device_limit"`

### Requirement: Kotlin 与 Swift 产物坐标固定
Android 产物 SHALL 为 `co.mp:mp-sdk`（cdylib `mp_sdk_ffi`，ABI `arm64-v8a`、`armeabi-v7a`、`x86_64`）；iOS 产物 SHALL 为 SwiftPM 产品 `MpSdk`（FFI 模块 `MpSdkFFI`，xcframework 切片 `ios-arm64`、`ios-arm64_x86_64-simulator`、`macos-arm64`），xcframework 由 CI 产出不入库。

#### Scenario: Android 生成与单测
- **WHEN** CI 执行 `./gradlew :mp-sdk:test`
- **THEN** 三个 ABI 的 `libmp_sdk_ffi.so` 均被打包且测试通过

#### Scenario: iOS 生成与单测
- **WHEN** CI 执行 `build-xcframework.sh` 后运行 `swift test`
- **THEN** xcframework 含三个切片且测试通过

### Requirement: Dart 与 C ABI 使用共享导出层
Dart 绑定 SHALL 通过前缀 `mp_sdk_ffi_*` 的 C ABI 调用内核，导出函数集与 `sdk/c-abi-core` 一致（JSON 入、JSON 出、不透明句柄、结果回调带 `req_id`）；上游 UakWeb 专用的 E2EE、raw messaging 与 feed 兼容导出 MUST 删除。

#### Scenario: 导出符号检查
- **WHEN** 对构建出的动态库执行符号列表检查
- **THEN** 只存在 `mp_sdk_ffi_` 前缀的导出，不含 `uakweb_` 前缀符号

### Requirement: Web 构建按用途分包
`@mp/sdk-wasm` SHALL 提供默认 `host` 构建（`file,media,store,request,updates,client-storage-indexeddb`）与 `console-dev`、`console-tenant`、`console-ops` 三个控制台构建，每个控制台构建只含自己的 management namespace；`console-dev` 与 `console-tenant` 产物 MUST NOT 含 `/api/v1/admin`，且 dev 包不含 `/api/v1/tenant`、tenant 包不含 `/api/v1/dev`。

#### Scenario: 控制台产物字符串扫描
- **WHEN** 扫描 `console-dev` wasm 产物的字符串表
- **THEN** 不含 `/api/v1/admin` 与 `/api/v1/tenant`

### Requirement: native 产物不含管理面路径
Android、iOS、Dart 产物 MUST NOT 含管理面代码或路径字符串 `/api/v1/admin`、`/api/v1/tenant`、`/api/v1/dev`。

#### Scenario: APK 字符串扫描
- **WHEN** 对 Android 示例 APK 执行 `strings` 扫描
- **THEN** 三个管理面路径均零命中

### Requirement: 产物体积在预算内
CI SHALL 为每次 PR 生成 `sdk/size-report.json`：Android `libmp_sdk_ffi.so`（arm64、非 im、strip）≤ 6 MB；iOS 增量（非 im）≤ 8 MB；wasm gzip `console-dev` / `console-tenant` ≤ 380 KB、`console-ops` ≤ 400 KB、`host` ≤ 2 MB。超出预算 10% MUST 使 CI 失败；单个 feature 增量与 `sdk/mp-sdk-core.md` §3 估值偏差超过 20% MUST 阻断合并直至估值经评审更新。

#### Scenario: 超出预算
- **WHEN** 某 PR 使 `console-dev` gzip 体积达到 420 KB
- **THEN** 体积检查失败并在报告中标出超出比例

#### Scenario: 报告入库
- **WHEN** 合并到主干
- **THEN** `sdk/size-report.json` 含每个产物的当前体积与预算

### Requirement: 绑定版本与内核同号发布
Kotlin、Swift、Dart 与 Web 宿主包 SHALL 与 `mp-sdk-core` 使用同一语义化版本（从 `0.1.0` 起），并在每个 HTTP 请求中以 `X-SDK-Version` 上报；F 阶段只发布 `0.x` 预发布版本。

#### Scenario: 版本一致
- **WHEN** 读取 Android 产物、SwiftPM 产品、npm 包的版本与 `MpSdk` 发出请求的 `X-SDK-Version`
- **THEN** 四者相同
