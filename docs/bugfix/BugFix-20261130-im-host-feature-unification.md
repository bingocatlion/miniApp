# 两种 IM 网关联合构建时保留各自的 Redis 配置

在同一个 Cargo 命令中构建 `mp-im-gateway` 和未选择 Redis 的 PostgreSQL 兼容宿主时，Cargo 为共享 `mp-im` 启用了 `redis-cache`。兼容宿主仍按自身 feature 传入较少的参数，限流与撤销装配都报 `E0061`。

兼容宿主未开启 Redis 时，使用固定签名的 `RateLimiter::from_env_local`、`PlatformRevocations::start_local` 和 `ClusterRuntime::start_local`。这些入口分别使用本地滑动窗口、PostgreSQL 周期扫描和进程内节点登记。启用 Redis 的宿主继续提供原缓存命名空间及撤销监听参数。

源码包的联合构建验收显式检查两种目标的 feature 和实际路由目录。
