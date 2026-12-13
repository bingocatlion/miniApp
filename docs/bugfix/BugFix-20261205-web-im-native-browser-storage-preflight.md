# BF-20261205-WEB-154 原生浏览器验收的磁盘预检

复用本机 PostgreSQL 和 Redis 容器的浏览器验收会创建及迁移隔离数据库。旧入口直接执行 Docker 容器检查，绕过了独立 Docker 验收已有的空间门槛。

入口现在先使用现有工作区与 Docker 数据卷检查。两处达到 20 GiB 且本地 daemon 可用后，再检查现有容器并进入数据库初始化。受控子进程把可用空间设为 19 GiB，验证返回具体原因和阈值，且无 Docker 调用。 [预检回执](../../openspec/changes/standalone-web-im/evidence/local-web-native-browser-storage-preflight.json)
