# F5 独立 IM 源码包的镜像构建

导出的 IM 源码包包含网关 Dockerfile、Docker 专用忽略规则以及启动说明。兼容宿主可作为独立 Auth 使用；网关的生产依赖图通过独立检查。Dockerfile 用构建镜像内固定版本的 Rust 执行 Cargo，避免在编译时安装工作区的格式化与 lint 组件。 [部署与运行](../detailed-design/services/mp-im.md#7-部署与运行)

修复前，源包合同因找不到网关 Dockerfile 失败。原构建命令在本机断网容器中尝试下载 Rust 工具链组件。原 Linux 测试启动器依赖 Docker 主机网络，macOS 的本机端口和密钥夹具需要经过 Docker Desktop 转发。新启动器只在宿主回环地址发布网关端口，通过 `host.docker.internal` 访问本机 PostgreSQL、Redis 和测试 Vault。地址变换保留原有身份参数，传给 Docker 的命令行只包含环境变量名。

从 `84b12f27` 导出 Rust 源码后搬移目录。先由 Docker 解析生产忽略规则，再用更新后的生产 Cargo 命令在 `--network none` 的 Rust 1.96 容器内编译出 Linux ARM64 release ELF。ELF 的 SHA-256 为 `c0a1cb8abb3ae3777562de731084eac11969dab10c45bcfad29c10649a26e896`。本机运行镜像复用已校验归档的 Debian 运行层并写入新 ELF，运行身份为 `10001:10001`。

两个容器与本机独立 Auth、Docker PostgreSQL 和 Redis 通过 WSS 合同。141 条迁移成功应用，跨节点实时送达 1 条，换节点重连按 PTS 补齐 5 条。对端已读回执和输入状态跨节点可见，P2P 旧证书被拒，平台会话撤销通过 Redis 广播和数据库巡检生效。Docker Desktop 启动器的 4 项测试通过。

撤销两项数据库权限后，网关就绪探针分别返回 503。恢复授权后，两次探针均重新返回 200。

源码包原生验收通过兼容 Auth、独立网关和迁移工具的构建、Auth 公开路由检查，以及搬移后的 ScyllaDB 兼容编译。
