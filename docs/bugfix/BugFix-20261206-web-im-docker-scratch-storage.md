# 独立 Web IM 验收临时目录的空间保护

当工作树和 Docker 数据各有 30 GiB、系统临时目录只剩 512 MiB 时，旧预检仍会访问 Docker 并报告可以开始。浏览器配置、验收回执等文件会写到临时目录，使用独立卷时需要单独测量。

临时目录要求 1 GiB 可用空间。构建工作树和 Docker 数据各要求 20 GiB。机器可读日志为临时路径附带自身的 `minimumBytes`。运行期继承该门槛。用例覆盖启动前拒绝访问 Docker，也覆盖临时目录从 2 GiB 降至 512 MiB 后仅停止和清理该验收项目。 [本地回执](../../openspec/changes/standalone-web-im/evidence/local-web-docker-scratch-storage.json)
