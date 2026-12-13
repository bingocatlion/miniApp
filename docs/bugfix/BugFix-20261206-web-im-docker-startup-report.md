# BF-20261206-WEB-248 Docker 浏览器入口保留启动磁盘报告

Docker 验收的启动脚本在空间不足时会返回完整报告。浏览器验收入口在收到失败报告时原先只抛出就绪断言，丢掉工作区、Docker 卷及临时卷的实测余量。

入口直接使用带报告的 `LocalStorageError`。同一错误保留 Compose 运行期间的磁盘报告和正常的项目清理顺序。

受控回归在 19 GiB 复现旧断言，将 19 GiB 读数和 20 GiB 门槛保留到测试结果，并核对 Docker 命令未被调用。实际从 Chromium 和 WebKit 的私聊已读重连入口尝试启动，两轮均在磁盘预检停止。 [预检与验收回执](../../openspec/changes/standalone-web-im/evidence/local-web-docker-read-reconnect.json)
