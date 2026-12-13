# 浏览器验收丢失 Docker 运行期磁盘报告

Compose 启动后，运行入口可能再输出一次磁盘保护失败报告。浏览器夹具一直解析缓冲区里的首份启动回执，最终只报告子进程退出码，遮住磁盘保护原因。

夹具现在顺序消费完整报告。发生运行期磁盘失败时，等待本轮清理结束后返回已有的 `LocalStorageError`。报告保留磁盘路径、可用字节和门槛。正常退出仍通过原退出检查。

回归在受控子进程就绪后模拟降至 19 GiB，首先复现报告丢失，修复后检查原始原因和样本。本轮项目仍按原路径停止并删除临时账号目录。 [回执](../../openspec/changes/standalone-web-im/evidence/local-web-docker-runtime-disk-report.json)
