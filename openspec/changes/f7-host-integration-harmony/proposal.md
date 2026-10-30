# Proposal

## Why

小程序能力经 dimina 的 ext 桥暴露。DD 已按 dimina 源码核实了三项限制：清单原样 GET、清单失败继续跑本地包、ext 处理器拿不到 appId。为此设计了清单令牌、`launch:check` 与启动票据，这些都要在基座阶段在四端真实宿主里跑通。Harmony 上游没有绑定，只能新写，也必须在 F 完成，否则 MVP1 无法覆盖四端。

## What Changes

- ext 桥框架：`MPAuth` / `MPFile` / `MPMedia` / `MPStore` / `MPIM` / `MPP2P` / `MPRequest` / `MPUpdate` 路由，事件名 `<Module>.<event>`，`__hello` 与 `bridge_version`，能力拦截（3004 / 9012），大载荷只传路径。
- appId 识别：`launch:check` 签发启动票据 `mplt_`，宿主放入启动 query `__mpt`（Android 拼进 `MiniProgram.path`，iOS / Harmony 写 `DMPLaunchConfig.query`，Web 拼进 `openApp` path）；交叉校验用 Android `registerApi(BaseApiHandler)`、Harmony 按 App 闭包、Web `registerApi` 的 `this.appId`。
- 订阅模型：`<x>.watch` / `<x>.unwatch` 一次性调用，`extOnBridge` 只收事件，不调用 `extOffBridge`。
- 清单令牌 `mpmt_` 的组装与轮换；启动前检查缓存规则（离线 24h，下架不过期）；按 dimina 已核实签名调用 install / uninstall / launch，Harmony 卸载串行化。
- Harmony 绑定新写：C ABI 头 → NAPI threadsafe function → ArkTS 包装 → `DMPContainerBridgesModule+Ext`。
- 四端 demo 宿主（Android、iOS、Harmony、Web）集成 mp-sdk。`@mp/miniapp-sdk` JS 壳的最小集（桥调用、票据读取、wx 兼容层骨架）。

泳道与工期：C2 主导，第 1–14 周。闸口 G3（Harmony hello 级 NAPI 可调用）、G4（示例小程序在四端经 `launch:check` 启动并完成桥往返；宿主内 IM 与 P2P 演示）。

不在范围：各 ext 模块的业务能力（文件、媒体、授权等在 MVP3 完成）；不修改 dimina 源码。

## Capabilities

### New Capabilities
- `sdk/host-bridge`：ext 桥协议、事件命名、调用方识别、能力拦截、订阅模型与错误回传。
- `sdk/host-launch`：设备注册、清单令牌、启动前检查、启动票据与下架强制执行。
- `sdk/harmony-binding`：Harmony 平台的 C ABI、NAPI 与 ArkTS 绑定行为。

### Modified Capabilities

（无）

## Impact

- 代码：`sdk/bindings-harmony`、`sdk/platforms/*` 的 ext 模块、`sdk/miniapp-js`、四端 demo 宿主。
- 依赖 dimina v1.8.0（只读集成）、f3（设备会话、宿主会话、`dist.launch.check`、清单令牌、种子示例小程序）、f6（内核与绑定）。
- 对应 F 退出标准第 6–7 条。
