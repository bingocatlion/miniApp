# 独立 IM 镜像补齐 RLS 构建输入

Linux 发布构建在编译 `mp-migrations` 时失败。它嵌入仓库的 `docs/detailed-design/db/rls-exempt.json`，镜像构建上下文的允许清单遗漏了该文件。用相同忽略规则执行最小 `COPY` 也复现了文件被排除。

将这一份 RLS 配置加入独立网关的上下文及镜像工作流的变更触发路径。CI 可在该配置更新时重新构建镜像。

隔离 Linux ARM64 中使用生产忽略规则运行最小容器构建。修复前 `COPY` 明确报告 1 个文件被过滤，修复后同一条 `COPY` 和镜像提交均通过。
