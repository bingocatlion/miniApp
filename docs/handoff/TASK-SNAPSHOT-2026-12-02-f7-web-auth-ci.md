# 独立 IM CI 的浏览器授权验收

兼容运行态作业通过 13/13。另一项 PostgreSQL 作业通过 16 项 SDK OAuth 测试，实际浏览器用例因运行器无法解析 `playwright-core` 失败。 [兼容作业](https://github.com/bingocatlion/miniApp/actions/runs/46899367566/job/143524412472) [失败作业](https://github.com/bingocatlion/miniApp/actions/runs/46899367566/job/143524413006)

在现有 PostgreSQL 作业前安装仓库锁定的 Playwright 及无头 Chromium，编译实际 Web 宿主、WASM 与示例小程序。Dimina 源码固定到 v1.8.0 提交，按其版本构建容器和 Worker。官方 pnpm 12 包通过 `pnpm dlx --allow-build=pnpm` 获取，允许其安装同版本原生启动程序。产物在 HTTP 回环夹具中使用，原工作流继续执行 `--include-ignored`，包括实际浏览器授权用例。 [上游版本](https://github.com/didi/dimina/releases/tag/v1.8.0) [构建脚本](../../sdk/scripts/prepare-web-auth-test.sh)

本机用重新构建的四类产物和 Docker PG17/Redis，分别在实际 Chrome 和 Playwright Chromium 159 无头浏览器中运行授权合同。两轮各通过 17 项，包含同意、拒绝、无效 scope、S256 兑换和授权落库，无跳过。CI 配置测试 18 项、Web 宿主 13 项和小程序 JS 27 项也通过。 [远端 Linux 作业](https://github.com/bingocatlion/miniApp/actions/runs/46904365781/job/143542358500)
