# Docker Desktop 磁盘镜像实际所在卷

Docker Desktop 支持移动虚拟机磁盘镜像。独立 Web IM 旧预检默认查看固定的宿主目录，也支持显式环境变量。没有显式变量时，迁移后的镜像卷可能已经低于门槛，预检却继续查询 Docker。

macOS 优先读取运行中的虚拟化进程打开的 `Docker.raw` 或 `Docker.qcow2`，对每个独立路径采样并保留原路径用于运行期重查。没有发现打开的镜像时沿用默认路径。`IM_DOCKER_DATA_PATH` 仍优先，预检只测量空间。 [Docker Desktop 官方说明](https://docs.docker.com/desktop/troubleshoot-and-support/faqs/macfaqs/#where-does-docker-desktop-store-linux-containers-and-images)

CLI 回归模拟含空格的迁移路径、同一镜像的重复行及部分后端未运行。迁移后镜像卷低于门槛时，进程返回空间报告，Docker 探测没有执行。 [验收回执](../../openspec/changes/standalone-web-im/evidence/local-web-docker-actual-volume.json)
