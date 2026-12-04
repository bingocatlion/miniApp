# F6 7.9 Android JitPack 阶段快照

SDK CI 已接入 Maven 发布制品组装。检查三个 ABI、JNI 导出、管理路径和绑定版本后，生成按语义化标签安装的 JitPack 发布目录。

## 本机验收

- Python CI 测试 23 项通过，覆盖不一致标签、被篡改 AAR 和单 ABI 拒绝。
- 离线 Gradle 8.7 从隔离 Maven 仓库解析了 `co.mp:mp-sdk:0.1.0` 及 JNA 运行时 AAR。此处使用合成 AAR 和实际项目生成的 POM。
- 现有本机 AAR 因含旧版客户端类被发布校验拒绝。

## 待验收

真实三 ABI CI 产物、JitPack 远程解析及其他渠道的真实发布仍属于 7.9。阶段测试完成后，F6 保持 48/73 项完成。 [本机回执](../gates/evidence/f6-local-jitpack-stage-20261204/receipt.json) [技术设计](../detailed-design/sdk/bindings.md#android-jitpack-预发布)
