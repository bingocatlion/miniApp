# BF-20261128-65 · 本地 ScyllaDB 初始化 CQL

Compose 指向早期的 `crates/backend/scylla/migrations`。配置回归报告目录不存在。初始化脚本中的命令替换返回空列表后，shell 仍以 0 结束。

本地 profile 改挂载 `crates/mp-server/scylla/migrations`。初始化在创建 keyspace 前检查迁移文件，按固定顺序执行，并向 Compose 返回 CQL 的失败退出码。

Compose 配置解析核对了真实挂载目录。三个脚本合同核对文件存在、空挂载失败、顺序及错误传播。Docker Engine 的本机 socket 超时，真实 ScyllaDB 容器和平台 OAuth 双库合同继续验收。
