# BF-20261127-28 · IM 集群默认 Redis 注册

Redis 7.4 双进程合同省略 `CLUSTER_REGISTRY_BACKEND` 时，第二个节点只读到 `[11]`，预期是 `[10, 11]`。两个进程已配置同一 Redis 和部署前缀。

编译 `redis-cache` 的 IM 集群默认连接 Redis。`CLUSTER_REGISTRY_BACKEND=inmemory` 保留显式进程内模式，缺少 Redis 功能或启动连接失败时也使用进程内注册表。

合同验证默认节点共享分片、不同部署前缀隔离、旧物理前缀覆盖和显式内存模式。跨节点实时消息投递由 4.4 的节点总线继续跟踪。
