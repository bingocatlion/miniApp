# BF-20261129-91 · 原生宿主独立构建

`mp-sdk-ffi` 在关闭 IM 后无条件触发编译错误。新增 UDL 合同在修复前实际失败，报告 `host-only bindings expose interface SdkClient`。

共用的文件、媒体与认证模型可独立编译。旧集成客户端、旧 Dart C ABI、Wire2 配置和文件协议诊断只在 IM 构建中启用。Dart 移动目标在构建时显式启用 IM。三组启用 IM 的过滤后 UDL 与修复前逐行一致。

无 IM 的 Rust 库测试通过 68 项。启用 IM 的库测试通过 171 项，两种构建各通过 2 项宿主合同。生成的 Swift 与 Kotlin JVM 通过同一无 IM 库执行初始化与关闭。该动态库用本次静态库在 macOS 上重链接，绕开默认调试链接产物的 LINKEDIT 对齐错误。该验证覆盖 macOS 本机运行。

`MATRIX_ONLY=bindings-ffi/host/non-im bash sdk/scripts/verify-feature-matrix.sh` 通过编译及 `mp-im-protocol` 依赖树反向断言。符号检查确认动态库导出 `MpSdkBuilder.build`，无旧集成客户端入口。 [宿主合同](../../sdk/bindings-ffi/tests/host_foundation_test.rs)
