# Docker 浏览器矩阵默认覆盖 Chromium 和 WebKit

默认执行 `pnpm --filter @mp/im-web test:acceptance:docker:matrix` 时，矩阵调度子进程，子进程缺省选择 Chromium。调用方需要另行设置环境变量补跑 Playwright WebKit。

矩阵入口核验产物后串行调度 Chromium、Playwright WebKit。每轮退出后才调度下一轮。任一轮失败会标明引擎并使命令失败，保留各场景原有的资源回收。显式设置 `MP_BROWSER_ENGINE` 可复跑一个支持的浏览器。

公开命令的隔离夹具覆盖两个引擎、三个测试套件、第二轮失败和单引擎复跑。修复前，默认入口只记录三项 Chromium 调度。夹具使用小型 SDK 二进制和子测试脚本验证调度。完整浏览器矩阵仍待新版 WASM。 [双引擎调度回执](../../openspec/changes/standalone-web-im/evidence/local-web-docker-dual-matrix-default.json)
