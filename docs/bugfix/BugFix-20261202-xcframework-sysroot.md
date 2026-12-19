# 为 xcframework 的每个目标选择 Xcode SDK

本机重建包含 Iroh 的 ARM64 模拟器切片时，`iroh-relay` 的链接器从命令行工具的 macOS SDK 加载 `Security.tbd`。链接失败，报告 iOS Simulator 目标与 macOS Framework 不匹配。

新增回归从带有旧 `SDKROOT` 的 Shell 启动实际打包脚本。修复前四次 Cargo 构建收到相同的 macOS SDK 路径。打包脚本现在用所选 Xcode 的 `xcrun` 为每个 Rust 目标选定 SDK，分别对应 macOS、iOS 设备及 iOS 模拟器。生成 Swift 绑定的宿主程序也显式使用 macOS SDK。设置只传入各自的 Cargo 进程。

工具链和静态门禁共六项通过。独立链接探针使用相同的模拟器 SDK 成功链接 Security Framework。Mach-O 构建信息记录 `IOSSIMULATOR`、最低系统 16.0 和 SDK 27.2。

```sh
node --test sdk/scripts/toolchain-env.test.mjs scripts/ci/static-checks.test.mjs
bash -n sdk/scripts/build-xcframework.sh
```
