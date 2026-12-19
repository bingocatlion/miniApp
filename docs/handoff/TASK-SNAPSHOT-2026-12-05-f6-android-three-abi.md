# F6 7.3 Android 三 ABI 发布 AAR 验收

在本机隔离工作树以 JDK 17、Android SDK 34 和 NDK `27.2.12479018` 执行 `build-android.sh --all-abis`。三个 Rust 目标生成的 UDL 一致，按同一份 UDL 生成的 Kotlin 与仓库绑定一致。Gradle 使用离线依赖缓存。 [复验命令](../detailed-design/sdk/bindings.md#android-发布产物校验)

| 验收项 | 结果 |
|---|---|
| Android 发布制品 | `co.mp:mp-sdk:0.1.0` 的 AAR 包含 `arm64-v8a`、`armeabi-v7a`、`x86_64`，各匹配 1,054 个 UniFFI 导出。三个 SDK ELF 的加载段对齐至少为 16 KiB，解压后管理面前缀零命中。 |
| Kotlin | 生成接口声明 `build` 与 `bindApp` 为 `suspend`，AAR 字节码中两者均带 `kotlin.coroutines.Continuation`。同步签名回归被发布门禁拒绝。 |
| Gradle | Debug 和 Release 各通过 57 项，各有 1 项既有 `demos_video.mov` 缺失用例跳过。 |
| Keystore | API 34 ARM64 模拟器通过 5 项测试，覆盖凭据隔离、密文认证、原子写入中断恢复及由存储的 Wire2 密钥启停 SDK。探针使用独立测试 App ID，验收后已卸载。 |
| 独立消费 | 本机 JitPack 安装入口把实际 AAR 和 POM 安装到隔离 Maven 仓库。启用 AndroidX 的独立 Gradle 工程离线解析 SDK 与 JNA AAR，通过公共 Kotlin 接口编译两个挂起调用。 |

ARMv7 与 x86_64 已通过制品验收。设备运行本次覆盖 ARM64。JitPack 远端渠道及 GitHub Actions 回执由 F6 7.9 和 7.8 跟踪。 [制品与测试回执](../gates/evidence/f6-local-android-three-abi-20261205/receipt.json) [OpenSpec 清单](../../openspec/changes/f6-sdk-core-and-bindings/tasks.md)
