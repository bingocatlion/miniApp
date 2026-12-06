# F6 11.1 IM 历史消息描述符精简

原生与 WASM SDK 的 ProtoJSON 历史改用构建时生成的描述符。生成器从 `StoredMessage` 与 `MessageContent` 跟踪递归类型依赖，保留字段、枚举、嵌套类型和文件导入。协议库继续提供全量描述符供其他入口使用。三个目标生成的历史描述符字节一致，从 617,106 降至 17,009 字节。 [绑定设计](../detailed-design/sdk/bindings.md) [结构化回执](../gates/evidence/f6-history-descriptor-slice-20261206/receipt.json)

对照与候选均使用 Android API 21、NDK 27.2 和相同编译参数。ARM64 基础 IM 库从 16,605,976 降至 16,002,320 字节，减少 603,656 字节（3.64%）。其中 `.rodata` 减少 598,016 字节。两个制品的 931 个动态导出、UDL、生成的 Kotlin 绑定、动态依赖及 16 KiB 加载对齐一致。 [历史测量](../../sdk/size-report.json)

负对照确认使用完整描述符会触发范围检查。修复后协议测试 13 项、原生绑定测试 170 项通过。Chrome 158 执行编译后的 WASM，并核对嵌套附件和 64 位字段的 ProtoJSON。签名 APK 内的 ARM64 库与测量制品逐字节一致。本机 API 34 模拟器上两个绑定账号在线收发 2 条，断线后补齐 5 条，历史和 Docker PostgreSQL 的会话位置 1–7 一致。 [验证回执](../gates/evidence/f6-history-descriptor-slice-20261206/receipt.json)

F6 为 67/73。基础 IM 相对上轮非 IM 宿主实测增加 6,256,208 字节，高于 2,400,000 字节的估值门限。上轮非 IM 宿主为 9,746,112 字节，距 6 MiB 预算还有 3,454,656 字节。11.1 继续跟踪 Android 宿主减重和逐 feature 增量。 [任务清单](../../openspec/changes/f6-sdk-core-and-bindings/tasks.md)
