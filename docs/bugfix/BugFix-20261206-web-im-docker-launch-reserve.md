# Docker 构建和启动之间低空间未及时拦截

编号 `BF-20261206-WEB-184`。影响独立 Web IM 的镜像构建和 Compose 验收入口。

前端构建后没有重新测量磁盘，短时间内可用空间下降时仍会启动镜像构建。磁盘监听也无法中止尚未返回的 `docker compose up`。受控测试分别复现了错误启动镜像构建及 Compose 命令在低空间后仍自然运行到结束。

构建和启动阶段复用 20 GiB 门槛并即时采样。长时构建和 Compose 启动由独立的进程组运行，便于同时停止 Docker CLI、插件和 pnpm 子进程。Compose 启动组退出后，清理步骤再回收本轮容器、卷和临时账号文件。

受控回归核对阶段间空间下降、运行中的插件终止及清理顺序。另用本机 Docker CLI 和临时插件确认终止会作用于插件进程。 [Docker 启动磁盘回执](../../openspec/changes/standalone-web-im/evidence/local-web-docker-launch-reserve.json)
