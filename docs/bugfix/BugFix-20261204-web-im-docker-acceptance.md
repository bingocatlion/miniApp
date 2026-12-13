# 独立 Docker 验收栈

本地验收此前需要单独准备已有数据库、Redis 和文件存储容器，再在宿主机启动编译好的 Auth 和网关。独立 Docker 入口将这些依赖归到每次生成的 Compose 项目。

- 运行容器发布网页、Wire2 和对象存储的三个回环端口，数据库及 Redis 隔离在该项目的容器网络命名空间。
- 构建及启动沿用空间预检。启动使用库内迁移和独立三账号种子，关闭时按本轮项目清理。
- Docker 环境已验证空容器就绪、数据库迁移、独立回收、静态资产及本地 socket 保护。完整 Linux 镜像连续两轮通过三账号登录、私聊文本、对象存储就绪与退出清理。 [Docker 验收回执](../../openspec/changes/standalone-web-im/evidence/local-docker-acceptance-stack.json)
- 首次 Linux 编译在 `mp-observability` 的 `include_str!` 处报缺少 `docs/contracts/log-fields.json`。本地镜像构建上下文补充三处源码引用的文档和配置。Cargo 的编译缓存由 BuildKit 按架构保存，镜像只带三个编译产物及运行时配置。
- 第一个可运行镜像的 Auth 程序却没有 `seed` 子命令。改为单独构建 Auth 并验证 `seed standalone-web-im --help`。随后补入 Auth 启动时读取的 `locales` 目录，修复 `zh-CN.toml` 缺失导致的启动失败。
- Auth 的本地存储通过 `APP__FILESYSTEM__LOCAL__BASE_PATH` 指向本轮可写临时目录，避免非 root 进程向镜像工作目录写入。
- 无浏览器模式保留一个运行句柄，收到退出信号后关闭并回收 Compose 项目。验收程序直接向拥有运行资源的进程发送停止信号，并识别从标准输出第一行开始的就绪回执。
