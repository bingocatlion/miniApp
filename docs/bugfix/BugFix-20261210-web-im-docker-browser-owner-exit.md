# BF-20261210-WEB-264 Docker 验收退出后的浏览器回收

验收服务已经就绪时，磁盘监控发现空间降至 19 GiB。验收子进程停止并清理本轮 Compose 项目，输出原始空间报告后退出。旧浏览器夹具仍在等待用例回调，真实 Chromium 持续连接直到回调超时。回归先以 `the browser stayed connected until its acceptance callback timed out` 复现。

浏览器夹具观察验收子进程的关闭事件。该事件发生在最终报告和 Compose 清理之后。浏览器用例与进程退出并行等待，退出先发生时立即关闭浏览器，同时保留原始磁盘报告。私聊重建和 Linux 推送也使用同一夹具，原有的产物摘要、登录和业务断言由对应入口继续执行。

Chromium 与 Playwright WebKit 各通过一次受控低空间场景。测试使用实际浏览器和受控 Docker 命令，确认回调超时前关闭浏览器，并核对本轮 Compose 操作和临时目录。真实私聊与 Linux 推送入口均在磁盘预检停止，完整矩阵继续跟踪。 [验收回执](../../openspec/changes/standalone-web-im/evidence/local-web-docker-browser-owner-exit.json)
