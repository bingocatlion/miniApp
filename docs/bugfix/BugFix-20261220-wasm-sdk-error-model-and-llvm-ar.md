# WASM SDK 错误模型与 ring 归档修复

## 问题

恢复 Web IM 的 WASM 构建后，`mp-sdk-wasm` 仍引用旧版 `SdkError` 枚举构造器，Rust 编译无法通过。首次链接还发现 Apple `ar` 生成的 ring 静态库只有空符号表，导致 `rust-lld` 报 `ring_core_0_17_14__limbs_mul_add_limb` 和 `ring_core_0_17_14__bn_from_montgomery_in_place` 未定义。

## 修复

- 将 WASM messaging 绑定和历史错误映射改为当前 `SdkError { diagnostic: SdkErrorKind, .. }` 结构，并使用 `SdkError::operation_cancelled()`。
- 构建使用 Homebrew `llvm-ar`，避免 Apple `ar` 对 ring WASM 目标归档时丢失成员。
- 按现有浏览器入口启用 `legacy-client` 和 `p2p`，保留 AuthManager、公开 MessagingClient 构造器和通话导出。
- 将前端 SDK 类型直接绑定生成的 WASM 声明，上传可选参数向绑定层传递显式 `null`。
- 更新 Rust 许可证清单的二进制摘要和新增 `serde_cbor`、`serde_bytes`、`half`、`untrusted` 依赖记录。

## 回归

`verify:sdk:standalone`、21 项预检、TypeScript、Vite 构建、4 项分发测试、326 项 Vitest 和 Chromium 137 项兼容测试通过。真实 Docker 私聊回复、基线矩阵、设备登出和 Web Push 通过。群聊、消息操作、附件和通话的四个完整场景仍有超时回执，未标记为完成。
