# F7 Harmony HAR 工程版本

`@mp/sdk`、`@mp/sdk-dimina` 与工程中的 NAPI 类型包清单随 `mp-sdk-core` 版本生成。Harmony 或共享 C ABI crate 版本不一致时，装配在输出工程前失败。

- RED 使用 0.2.3 的 Cargo 版本夹具，三个生成清单仍为 0.1.0。
- GREEN 的 13 项本机 SDK 装配测试通过，覆盖版本继承及原生 crate 版本不一致拒绝。CI 接线位于 `sdk-static`。
- 使用现有 Dimina 1.8.0 和先前交叉链接的两种 ABI 重建了 DevEco 工程。两个 SDK 包为 0.1.0，SDK 包与 Dimina 集成包的依赖图正确，两个 ELF 的摘要与输入一致。 [本机工程装配回执](../gates/evidence/f7-local-harmony-har-version-20261205/receipt.json)

F7 10.5 的正式 HAR 编译、Hvigor 和设备验证待完成。本机只有 OpenHarmony native 工具链。
