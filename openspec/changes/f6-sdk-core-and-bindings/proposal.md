# Proposal

## Why

宿主 SDK 与控制台 SDK 共用一个 Rust 内核。上游 `uakweb-sdk-core` 约 15 万行，另有绑定与平台壳约 11 万行，但它用全局 runtime 和 `block_on`，还有同步 HTTP 路径。不在基座阶段改成每实例 runtime + 纯异步并稳定下来，后续每个能力模块都会在线程与生命周期问题上返工。

## What Changes

- fork `crates/uakweb-sdk-core` 全部模块为 `mp-sdk-core`，按 `docs/detailed-design/migration/sdk-fork-plan.md` 与 `sdk/mp-sdk-core.md` 改名与重组；IM 增量同步的 `updates/` 与小程序更新 `mini_updates/` 分开。
- 运行时改造：每实例 tokio runtime、纯异步、删除 `api_client.rs` 同步 ureq 路径；CI grep 禁 `block_on`。
- feature 矩阵：核心 `file`、`media`、`store`、`updates`、`request`；`management-dev` / `-tenant` / `-ops`；可选 `im`、`im-group`、`p2p`、`p2p-iroh`、`animation`、`e2ee`（仅预留）、`ffmpeg-linked`。
- 两阶段初始化（Foundation → `bind_app` 返回 `AppSession`）、就绪向量、按 appId 命名空间隔离、各面 CredentialProvider、错误映射到错误码词典与 9000 段。
- 绑定：复制 `sdk/bindings-ffi`（UniFFI → Kotlin / Swift、Dart C ABI）与 `sdk/bindings-wasm`，`udl_filter` 按 feature 导出；新增 `MpSdk`、`AppSession`、`bridge_invoke` 入口。
- `im`、`p2p` 客户端模块运行态，与 f5 联调；`animation` 只迁移（编译 + 上游测试全绿）。
- 包体积预算与测量（SC 测试）。

泳道与工期：C1 主导，第 1–14 周。闸口 G2（四目标编译）、G3（三套绑定可生成）、G4（无 `block_on`、体积在预算内、IM / P2P 客户端端到端）。

不在范围：Harmony 绑定（f7）；业务能力 API 的服务端部分（MVP3）。

## Capabilities

### New Capabilities
- `sdk/core-runtime`：SDK 实例生命周期、两阶段初始化、线程与异步规则、命名空间隔离、错误映射、离线队列。
- `sdk/platform-bindings`：Kotlin、Swift、Dart、Web 绑定的导出面、feature 过滤与版本发布。

### Modified Capabilities

（无）

## Impact

- 代码：`sdk/core`、`sdk/bindings-ffi`、`sdk/bindings-wasm`、`sdk/platforms/*`。
- 编译目标：`aarch64-linux-android`、`aarch64-apple-ios`、`wasm32-unknown-unknown`、主机目标。
- f7（宿主接入）与 f8（控制台 SDK wasm）依赖本 change。
