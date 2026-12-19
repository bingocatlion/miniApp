# F7 Harmony Dimina 容器双架构构建

宿主演示生成的 Dimina 模块现在声明 `arm64-v8a` 和 `x86_64`。生成工程使用本项目的 CMake 入口加载 Dimina 1.8.0。该入口仅在 x86_64 下从容器及 WAMR 移除 `-march=armv8-a`，并为 WAMR 的 `posix_memmap.c` 引入 OHOS NDK 的 `asm/mman.h`。复制前后的 Dimina CMake 文件哈希相同。 [运行说明](../../examples/host-demo/harmony/README.md#准备-deveco-工程)

使用本机 OpenHarmony 5.0.1 NDK、CMake 3.28.2 和 Clang 15.0.4，直接编译原始 x86_64 入口时出现 `unknown target CPU 'armv8-a'`。去掉该参数后，WAMR 编译报 `use of undeclared identifier 'MAP_32BIT'`。修复后同一套源码在两种 ABI 下都成功链接 `libdimina.so`，ELF 头、SONAME、N-API 注册依赖及 WAMR 导出符合预期。ARM64 保留原有 51 个编译单元的 ARM 参数。 [构建回执](../gates/evidence/f7-local-harmony-dimina-dual-abi-20261210/receipt.json)

宿主工程使用官方 `v1.8.0` 归档再次装配，原生源码与本次编译输入一致。SDK 装配合同 18 项通过，其中 3 项覆盖 Harmony。SDK 静态扫描和工作流合同 19 项通过。当前只有 OpenHarmony 原生工具链，HDC 未找到设备。F7 保持 49/67，3.4 的 Hvigor 界面测试、10.5 的 HAR 打包和 11.1–11.3 的 Harmony NEXT 分发验收继续跟踪。 [OpenSpec 清单](../../openspec/changes/f7-host-integration-harmony/tasks.md)
