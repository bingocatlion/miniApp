# Spec Delta

## Purpose

定义 HarmonyOS NEXT 上 mp-sdk 的新写绑定（C ABI → NAPI → ArkTS）的对外行为：句柄与内存所有权、异步结果与订阅的线程投递、宿主 Port 回调、ext 模块按 `DMPApp` 注册与交叉校验，以及产物与 CI 门禁，使 Harmony 宿主与其他三端行为一致。

## ADDED Requirements

### Requirement: C ABI 以 JSON 交换数据
Harmony 绑定的 C ABI（`include/mp_sdk.h`）MUST 以不透明句柄 `MpSdkHandle*` 表示 SDK 实例，所有入参与结果为 UTF-8 JSON 字符串；SDK 返回给调用方的字符串 MUST 由 `mp_sdk_free_string` 释放，句柄由 `mp_sdk_free` 释放；`mp_sdk_create` 失败时返回空句柄并经 `err_json` 给出 `{code, error_key, …}`。

#### Scenario: 非法配置创建失败
- **WHEN** 以缺少 `base_url` 的 `config_json` 调用 `mp_sdk_create`
- **THEN** 返回空句柄，`err_json` 解析后 `code=1001`

#### Scenario: 字符串释放
- **WHEN** 调用 `mp_sdk_readiness_json` 后对返回值调用 `mp_sdk_free_string`
- **THEN** 在 ASan 构建的测试中无泄漏与重复释放报告

### Requirement: 异步结果按请求号回调
`mp_sdk_bridge_invoke`、`mp_sdk_prepare_launch`、`mp_sdk_shutdown` MUST 立即返回，结果经 `mp_result_cb(req_id, code, json, user)` 回调，`code=0` 表示成功、非 0 时 `json` 为桥失败体；每个 `req_id` 的回调 SHALL 恰好触发一次。

#### Scenario: 恰好一次回调
- **WHEN** 并发发起 100 个不同 `req_id` 的 `mp_sdk_bridge_invoke`
- **THEN** 收到 100 次回调，每个 `req_id` 各一次

#### Scenario: 失败码透传
- **WHEN** 以错误票据调用 `mp_sdk_bridge_invoke`
- **THEN** 回调 `code=1302`，`json` 含 `details.reason="ticket_mismatch"`

### Requirement: NAPI 返回 Promise 并在 ArkTS 线程完成
NAPI 模块 `libmp_sdk_napi.so` 暴露给 ArkTS 的异步方法 MUST 立即返回 Promise；SDK runtime 线程上的回调 SHALL 经 `napi_threadsafe_function` 以非阻塞方式投递到 ArkTS 线程后再 resolve 或 reject，不得在非 ArkTS 线程触碰 napi 值。

#### Scenario: Promise 在 ArkTS 线程完成
- **WHEN** ArkTS 调用 `sdk.bridgeInvoke('MPAuth','MPAuth.__hello', json, appId)`
- **THEN** 调用同步返回 Promise，Promise 的 then 回调在 ArkTS 主线程执行并得到 `bridge_version=1`

### Requirement: 宿主 Port 回调不阻塞 ArkTS 线程
需要 ArkTS 实现的宿主 Port（SecureStorage、VirtualPathResolver）经 `mp_port_cb` 同步回调时，SDK MUST 只在其 runtime 的 blocking 线程池中等待结果；ArkTS 线程 SHALL NOT 出现任何同步等待。违反时 debug 构建断言失败，release 构建记录并返回 `9030 BindingThreadViolation`。

#### Scenario: Port 等待线程
- **WHEN** 设备会话建立期间 SDK 经 `mp_port_cb` 读取 SecureStorage
- **THEN** 等待发生在 blocking 线程池线程，ArkTS 线程在此期间无阻塞（BD-04）

### Requirement: 订阅句柄与幂等取消
`mp_sdk_bridge_subscribe` MUST 返回非 0 的 `sub_id`，事件经 `mp_event_cb` 投递并由 NAPI 转到 ArkTS 线程；`mp_sdk_unsubscribe` SHALL 幂等、可在任意线程调用，调用后该 `sub_id` 不再收到事件。

#### Scenario: 重复取消
- **WHEN** 对同一 `sub_id` 先后调用两次 `mp_sdk_unsubscribe`
- **THEN** 两次均无错误，第一次之后不再有事件投递

### Requirement: 按 DMPApp 注册 ext 模块
Harmony 宿主 MUST 在创建 `DMPApp` 之后、启动之前调用 `registerMpExtModules(app, sdk)`，经 `DMPApp.registerExtModule` 为已编译模块逐一注册；注册闭包 SHALL 取 `app.appConfig.appId` 随每次调用传入 SDK，与 `__mp.appId` 及票据绑定 appId 比对，不一致返回 `1302`。

#### Scenario: 闭包 appId 不一致
- **WHEN** 为小程序 A 注册的闭包收到 `__mp.appId` 为 B、票据属于 B 的调用
- **THEN** 调用失败 `1302`（BD-03）

#### Scenario: 注册早于启动
- **WHEN** Harmony demo 宿主启动示例小程序
- **THEN** `registerMpExtModules` 在 `launch` 之前完成，小程序首个 `MPAuth.__hello` 成功

### Requirement: DMPMap 转换不依赖 dimina JSON 方法
ArkTS 包装层与 dimina 交换数据时 MUST 使用 `DMPMap` 的公开 `get`、`set`、键枚举接口与标准 `JSON.parse` / `JSON.stringify` 完成 JSON ⇄ `DMPMap` 转换。Dimina 1.8.0 通过 `toMap().keys()` 枚举键。嵌套对象与数组往返后语义不变。

#### Scenario: 嵌套结构往返
- **WHEN** 将 `{"a":{"b":[1,"x",{"c":true}]},"n":null}` 转为 `DMPMap` 再转回 JSON
- **THEN** 结果与原 JSON 深度相等

### Requirement: Harmony 启动票据注入
Harmony 宿主启动小程序时 MUST 把票据写入 `DMPLaunchConfig.query` 的 `__mpt` 键，清单 URL 写入 `DMPAppConfig.updateManifestUrl`；`action="uninstall"` 时调用 `DMPAppManager.uninstallMiniProgram(appId, clearUserData)` 且与其他安装 / 卸载操作串行。

#### Scenario: Harmony 票据到达
- **WHEN** Harmony demo 宿主经 `startMiniProgram` 启动示例小程序
- **THEN** 小程序 `getLaunchOptionsSync().query.__mpt` 等于本次票据（BR-08）

### Requirement: 安全存储使用系统 Asset Store
Harmony 的 SecureStorage Port MUST 以 Asset Store Kit 持久化设备私钥与 token 族，按 `(ns, key)` 隔离；读取不存在的键 SHALL 返回空而非错误。

#### Scenario: 读不存在的键
- **WHEN** 首次启动时 SDK 读取 `ns="device", key="device_key"`
- **THEN** Port 返回空，SDK 随后生成新密钥并写入

### Requirement: 产物与目标
Harmony 绑定 MUST 以 Rust target `aarch64-unknown-linux-ohos` 与 `x86_64-unknown-linux-ohos` 构建，产出 ohpm 包 `@mp/sdk`（不依赖 dimina）与 `@mp/sdk-dimina`（ext 注册、路径解析与启动包装，依赖 dimina），版本号与 `mp-sdk-core` 相同。

#### Scenario: 双包依赖关系
- **WHEN** 检查发布的 `@mp/sdk` 的 `oh-package.json5`
- **THEN** 其依赖中不含 dimina，`@mp/sdk-dimina` 依赖 `@mp/sdk` 与 dimina

### Requirement: Harmony CI 门禁
CI MUST 对 Harmony 绑定执行：两个 ohos target 编译、`hvigorw test` 单元测试、`sdk/tests/bridge-fixtures` 跨端 fixture、`grep -R "block_on" sdk/bindings-harmony/src` 零命中；任一失败阻断合并。

#### Scenario: 引入 block_on
- **WHEN** 合并请求在 `sdk/bindings-harmony/src` 中新增一处 `block_on`
- **THEN** CI 失败并阻断合并
