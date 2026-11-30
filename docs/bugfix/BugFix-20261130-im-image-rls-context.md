# 独立 IM 镜像补齐 RLS 构建输入

Linux 发布构建在编译 `mp-migrations` 时失败。它嵌入仓库的 `docs/detailed-design/db/rls-exempt.json`，镜像构建上下文的允许清单遗漏了该文件。用相同忽略规则执行最小 `COPY` 也复现了文件被排除。

将这一份 RLS 配置加入独立网关的上下文及镜像工作流的变更触发路径。CI 可在该配置更新时重新构建镜像。

隔离 Linux ARM64 中使用生产忽略规则运行最小容器构建。修复前 `COPY` 明确报告 1 个文件被过滤，修复后同一条 `COPY` 和镜像提交均通过。

源提交 `927246698eae719eb188c368b950591cbc31beff` 使用生产 Dockerfile 完成 `linux/arm64` release 镜像构建。镜像 ID 为 `d6f1199153aa9b7584f75e91651434c8af688e6d15366ce265bee361955353ae`。独立 Auth 与两台相同镜像的网关使用本机 PG17.12 和 Redis，通过 WSS 就绪、跨节点投递 1 条、换节点补齐 5 条及 P2P 吊销。夹具端口通过隔离 Linux 虚拟机的回环 SSH 转发。

本地导出产物为 `mp-im-gateway-linux-arm64-92724669.tar.gz`，归档 SHA-256 为 `1966271048ebebe43a9a8daf7f05b6c03330dce45233ec8d9746c9bad150babf`。从归档在独立镜像存储重载后，镜像 ID 一致，运行 UID 为 10001。独立 ELF 从重载镜像导出并校验。AMD64 远端作业未分配 runner，执行步骤为 0。 [远端运行回执](https://github.com/bingocatlion/miniApp/actions/runs/46374571787)
