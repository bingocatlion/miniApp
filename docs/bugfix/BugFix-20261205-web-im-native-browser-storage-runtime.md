# 本机浏览器验收运行期磁盘保护

复用本机 PostgreSQL 和 Redis 的浏览器夹具曾只在启动前读取两处卷的可用空间。受控验收在调用迁移器后把余量从 21 GiB 降为 19 GiB，原路径未返回磁盘不足报告。

夹具沿用原门槛持续检查。余量下降后向本轮迁移和服务启动传播中止信号，已启动的浏览器也会关闭。公用入口输出磁盘报告，已有清理路径按次删除库、角色和账号文件。

两条回归覆盖迁移中途退出与 Chromium 已打开后的关闭。它们核对本轮数据库的创建与删除、角色回收及临时目录，使用受控 Docker 命令避免触碰共享容器。 [运行期磁盘保护回执](../../openspec/changes/standalone-web-im/evidence/local-web-native-browser-storage-runtime.json)
