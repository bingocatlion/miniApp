# F6 11.1 iOS 与控制台 WASM 体积验证

在源码基线 `1eb9b9d6a827` 上复测非 IM iOS 宿主和三套控制台 Release 制品。四项本机体积均低于对应预算，Android 仍超过 6 MiB。 [体积报告](../../sdk/size-report.json)

## iOS ARM64

Xcode 27.2 为同一 Swift 宿主分别链接控制组和 SDK 组。SDK 启用宿主、原生 TLS 及内置 SQLite。两个制品均通过本地 ad hoc 签名验证、ARM64 和 iPhoneOS 平台检查。两种 Rust 构建使用相同的 UDL，598 个公开 Rust FFI 符号逐项一致。

| Rust 和剥离选项 | IPA 增量 |
| --- | ---: |
| 默认 Release，`strip -S` | 10,705,196 字节 |
| 默认 Release，`strip -S -x` | 9,603,532 字节 |
| `opt-level=z`、fat LTO、单个 codegen unit，`strip -S -x` | 5,381,080 字节 |

优化后 IPA 增量为 5.13 MiB，解压后 Payload 增量为 9.72 MiB。本机钥匙串未找到 iOS 签名身份，正式分发的 App Thinning Size Report 仍待验证。 [复验命令](../detailed-design/migration/sdk-fork-plan.md#6-体积测量)

## 控制台 WASM

| 产物 | 原 Release gzip 字节 | 优化后 gzip 字节 | 预算字节 |
| --- | ---: | ---: | ---: |
| console-dev | 422,572 | 338,732 | 380,000 |
| console-tenant | 361,738 | 290,355 | 380,000 |
| console-ops | 338,940 | 274,197 | 400,000 |

发布脚本先应用 Rust 体积优化，再执行原有的 Binaryen 优化和门禁。三份最终制品通过本机 Chrome 合同，验证目录方法、管理面路由隔离、会话凭据隔离及公开请求匿名。 [故障与修复](../bugfix/BugFix-20261206-console-wasm-rust-size-profile.md)

F6 保持 60/73。11.1 继续跟踪 Android 体积、正式 iOS 分发结果、各 feature 增量与每 PR 体积汇总。 [OpenSpec 任务](../../openspec/changes/f6-sdk-core-and-bindings/tasks.md)
