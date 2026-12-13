# BF-20261210-WEB-262 Docker Desktop 镜像探测失败

macOS 的预检使用文件描述符查找 Docker Desktop 正在写入的镜像。探测程序出错时，旧版使用默认目录估算余量，镜像所在的另一个卷可能被漏查。

预检对探测错误、超时和截断返回 `storage_unavailable`，并标记 `probe: docker_desktop_image`。探测结束且未发现镜像时仍检查默认目录。已核实镜像位置时，可向预检与验收命令设置 `IM_DOCKER_DATA_PATH`。工作区和 Docker 数据卷各保留 20 GiB 余量。

新增子进程回归让镜像探测返回错误，核对结构化回执、退出码和 Docker 未被调用。原有迁移镜像测试继续核对同一镜像重复出现时只测量一次。 [验收回执](../../openspec/changes/standalone-web-im/evidence/local-web-docker-image-probe-failure.json)
