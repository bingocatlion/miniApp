# BF-20261201-08 IM 源码包携带 ScyllaDB 迁移资源

IM 源码包保留了兼容宿主的 `scylla-backend` feature。设备令牌仓储在编译时嵌入设备槽位和引用版本两条 CQL 迁移，原导出清单遗漏了它们所在的目录。

修复前，包内资源检查以 `exported IM host is missing the ScyllaDB migrations` 退出。用原导出目录编译 `diesel-backend,im,scylla-backend,redis-cache,mq-nats` 也因找不到 000036 和 000037 的 `up.scylla.cql` 失败。

导出器现在随包收集整个 `crates/mp-server/scylla/migrations` 目录。构建合同逐个检查源提交的 CQL 文件，并在移动导出目录后验证 ScyllaDB、Redis 和 NATS 组合。兼容宿主可配置 ScyllaDB，平台身份和凭据签发使用 PostgreSQL。

本地验收链接了包内的 `mp-server`、`mp-im-gateway` 与 `mp-migrate`，并检查路由和生产依赖。移动目录后，`mp-migrate` 和带 `scylla-backend,redis-cache,mq-nats` 的兼容宿主通过编译。此次验证覆盖源码包的 ScyllaDB 构建输入与编译组合。

包内程序在 PostgreSQL 17.12 和 Redis 上通过双节点收发与补齐、停机外推写回、凭据签发及双宿主 SDK 四项合同。播种测试程序因本机磁盘不足损坏，重建后单独复跑 G4 并得到回执 `01a22dda-0f86-7262-8557-d2f665cc51df`。ScyllaDB 实库继续按存储运行验收跟踪。
