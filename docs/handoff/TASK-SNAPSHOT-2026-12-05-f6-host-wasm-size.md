# F6 默认宿主 SDK 体积验收

默认 Web 宿主的 Linux CI 从锁定的 workspace 构建 `host,js,single-threaded`，生成浏览器产物并优化 WASM。WASM 与 JS 加载器的 gzip 合计上限为 2,097,152 字节。

本机 7 项门禁测试通过。此前已有的浏览器包按同一计量规则测得 gzip 合计 1,609,528 字节。本次使用锁定依赖重新构建 Android 和 Web Release 制品，两者均包含契约标识 `1cccadc46d89-d8b7153b`，记录了分文件的大小和摘要。 [体积报告](../../sdk/size-report.json)

| 产物 | 实测 | 上限 | 结果 |
| --- | ---: | ---: | --- |
| Android ARM64 `android,host`，剥离符号 | 17,354,192 字节 | 6,291,456 字节 | 超出 11,062,736 字节 |
| Web `host,js,single-threaded`，WASM 与加载器 gzip 合计 | 615,768 字节 | 2,097,152 字节 | 通过 |

Android 使用 NDK `27.2.12479018` 的 API 24 链接器和 16 KiB 页对齐，依赖树确认无 IM crate。Android 需继续减小体积，再补 iOS 安装包增量、管理端 WASM 和 feature 增量的完整测量与 CI 校验。F6 11.1 继续跟踪这些验收项。

使用相同 NDK 为 Cargo target 设定对应的链接器、C/C++ 编译器和归档工具。执行以下命令构建 Android 非 IM 档位，再用该 NDK 的 `llvm-strip --strip-unneeded` 剥离符号并计量文件字节数。Web 复验遵循下文的门禁命令。

```sh
cargo rustc --locked --offline -j 2 -p mp-sdk-ffi --lib --crate-type cdylib \
  --target aarch64-linux-android --release --no-default-features \
  --features android,host -- -Clink-arg=-Wl,-z,max-page-size=16384
```

[配置与复验命令](../bugfix/BugFix-20261205-host-wasm-size.md)

## Android 体积优化试验

在相同 Android 目标、工具链和 feature 下，为同一个 `cargo rustc` 命令单独设置 `CARGO_PROFILE_RELEASE_OPT_LEVEL=z`、`CARGO_PROFILE_RELEASE_LTO=fat`、`CARGO_PROFILE_RELEASE_CODEGEN_UNITS=1`。剥离后的库为 8,381,152 字节，较默认 Release 减少 51.7%，离预算仍差 2,089,696 字节。

两份 ELF 的 594 个动态导出名称一致，动态库依赖也一致。这里只验证了制品和符号清单，Android 运行时验收仍需实测。试验参数仅在此轮构建启用。
