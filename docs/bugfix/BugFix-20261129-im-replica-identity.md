# BF-20261129-105 · IM 双副本共享注册表的节点身份

预发清单定义两个网关副本。默认 Updates 配置只有一个分片，未启用 Redis 跨节点转发。开启第二个分片后，如果两个网关都用默认节点号 `0` 注册，后启动的实例会覆盖先启动的实例。两个受限 PostgreSQL 登录的网关都返回 HTTP 200，但 RED 中 Redis 的共享节点数是 1，预期为 2。

清单设置两个分片并注入各自的 Pod UID。网关以 SHA-256 派生 53 位正整数节点号，使 JSON 客户端能精确读取。集群注册、连接元数据和 outbox 租约共用身份解析。显式节点号仍优先。

本地启动两个实际 `MP_ROLE=im` 进程，使用同一个受限 PG17 登录及 Redis 命名空间。两个就绪探针通过，Redis 中存在两个不同节点，转发频道收到两个订阅。另一个合同通过实际 OAuth 和 Wire2 将发送方与收件方接到不同网关，由协议后台消费者和 Redis 投递已提交的私聊。Kustomize 渲染检查通过。

跨网关私聊合同期间，授权策略 outbox 在并发运行 `ensure_schema` 时出现 `tuple concurrently updated`。后续已切换为基线迁移管理表和索引。 [修复记录](BugFix-20261129-im-authorization-policy-runtime-ddl.md)
