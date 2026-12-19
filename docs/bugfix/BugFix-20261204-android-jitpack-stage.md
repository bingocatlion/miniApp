# BF-20261204-F6-JITPACK-01 · Android JitPack 制品交接

Android CI 产出 AAR 与 POM。JitPack 需要按 Git 标签把发布文件安装到 Maven Local。直接从 Android Gradle 发布任务探测本地安装时，离线配置因 Dokka 1.4.32 未缓存而失败。本机旧 AAR 另含旧版 `SdkClient` 和 `SdkConfig`，触发原有发布门禁。

把 Android 原生编译继续放在 SDK CI。三个 ABI、JNI 导出、管理路径和版本验证通过后，生成带 SHA-256 的 JitPack 发布目录。独立 POM 保留 Maven 依赖与 JNA AAR 类型。JitPack 的安装入口核对标签及摘要后一次安装两个文件，重复安装时检查现有字节。

首个回归以 `NotImplementedError` 触发失败，完成后 Python CI 套件 23 项通过。另用合成 AAR 和项目生成的 POM 运行离线 Gradle 8.7 消费，解析到 SDK AAR、JNA AAR 和既有运行时依赖。 [本机回执](../gates/evidence/f6-local-jitpack-stage-20261204/receipt.json)
