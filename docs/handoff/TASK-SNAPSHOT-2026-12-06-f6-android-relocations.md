# F6 11.1 Android ARM64 API 下限与重定位体积

使用 Rust 1.96.0、NDK 27.2.12479018 和 `android,host` 构建非 IM ARM64 库，保留完整宿主接口。三份库均使用 `opt-level=z`、fat LTO、单个 codegen unit 和 16 KiB LOAD 对齐。

| 制品 API 下限 | 动态重定位 | 重定位段字节 | 剥离后库字节 |
| --- | --- | ---: | ---: |
| 21 | ELF RELA | 604,944 | 11,195,144 |
| 24 | ELF RELA | 604,944 | 11,186,960 |
| 24 | Android APS2 | 78,101 | 10,662,656 |

API 24 在相同功能和链接参数下仅更换重定位编码便节省 524,304 字节。三份的 602 个动态导出及生成的 UDL 逐项一致。Android 从 API 23 起支持 APS2，现有 AAR 的兼容下限为 API 21，发布规格按该下限维持。 [Android NDK 指南](https://android.googlesource.com/platform/ndk/+/ndk-r28-release/docs/BuildSystemMaintainers.md#relr-and-relocation-packing)

API 21 和 API 24 测试 APK 内的库分别与实测制品逐字节一致。在本机 API 34 ARM64 模拟器运行两个 APK，均通过真实签名绑定及 20 轮 SQLite 写后读。最长 SDK 主线程片段分别约 7.46 ms 和 9.21 ms。API 21 链接图包含 6,513,904 字节代码及约 2.53 MiB 异常展开表。 [Android 冷启动合同](../../examples/host-demo/android/README.md#android-sdk-冷启动与主线程基线)

测量脚本默认构建 API 21，支持显式指定其他 API 下限。它记录体积与预算结果，并核对 ELF 架构、LOAD 对齐、管理面隔离和重定位标记。Android 的 6 MiB 预算继续由 11.1 跟踪，F6 保持 60/73。 [复验命令](../detailed-design/migration/sdk-fork-plan.md#6-体积测量) [OpenSpec 任务](../../openspec/changes/f6-sdk-core-and-bindings/tasks.md)
