# F6 SDK 本机编译矩阵

F6 2.9 已通过。Rust 1.96.0 的离线矩阵在 macOS ARM64 退出 0，32 个编译组合、5 个预期拒绝与 15 个依赖图断言共 52 项通过，无跳过。编译覆盖主机、Android、iOS、OHOS、Web 宿主和三个控制台 WASM 包。Android 使用与发布 AAR 一致的 feature。 [矩阵回执](../gates/evidence/f6-sdk-feature-matrix-20261205/receipt.json)

首次原生测试复用了历史 Cargo 制品，OAuth 回执字段和当前源码不一致。本机对归档类型做了独立编译探测，确认缓存同时包含旧版和当前版回执。

定向清理 `mp-contract` dev 制品后，重新执行工作流的两条实际命令。默认套件通过 396 项，动画套件通过 410 项，均零失败，各有 51 项既有 ignored。F6 1.5 与 2.10 的远端作业仍待验收。 [原生测试回执](../gates/evidence/f6-sdk-native-suites-20261205/receipt.json)

```sh
CARGO_NET_OFFLINE=true bash sdk/scripts/verify-feature-matrix.sh
```
