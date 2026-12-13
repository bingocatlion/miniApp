# BF-20261210-WEB-263 Docker 运行镜像不可用回执

之前通过磁盘和 Docker 连接检查后，所选镜像如果不可用，启动入口只打印通用异常。浏览器验收只知道子进程提前退出，无法定位镜像。

镜像检查失败时，启动入口返回 `runtime_image_unavailable`、退出码 1 和已选择的镜像引用。浏览器验收保留该回执。两种入口都在分配 Compose 资源之前停止。

新增回归核对失败码、回执、调用顺序和空的临时目录。真实 Docker 使用此前的镜像引用复验两种入口。 [验收回执](../../openspec/changes/standalone-web-im/evidence/local-web-docker-runtime-image-unavailable.json)
