# 宿主启动拒绝的错误契约

F7 6.4 要求平台拒绝时向宿主提供 `9018 LaunchRefused` 和动作详情。Rust 签名测试原先只能取得 `allowed=false` 的计划。Web 测试复现了通用 `Error` 缺少 `name` 和 `error_key`。

Rust 在宿主入口使用 `LaunchPlan::require_allowed()`，Web 的 `startMiniProgram` 抛出 `LaunchRefused`。两端使用 `9018` 和 `sdk.launch_refused`。拒绝计划无票据，签名测试也验证旧票据失效。Chrome 确认 `keep` 保留清单，`uninstall` 清除清单，两种场景都没有容器视图。

桥目录查找与带有效票据的桥调用均把 `MPUpdate.LaunchRefused` 判为未知事件。修改 Web 源码后先运行包的 `build`，Chrome 合约读取已构建的 `dist`。
