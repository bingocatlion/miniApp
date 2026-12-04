# 单节点 Redis 缓存连接复用

F3 15.4 的短时压测在达到生产设计速率前出现连接超时与丢弃迭代。本机 Docker 和直接运行的 PostgreSQL、Redis 均能复现。冷清单仍有成功响应，说明迁移、令牌和发布夹具正常。Redis 合同复现发现，32 个通过 `CacheClient::from_topology` 并发取得的单节点缓存句柄分配了 32 个 TCP 连接。

单节点拓扑现在为同一个缓存客户端初始化一个 Redis `ConnectionManager`，各次缓存操作使用其共享命令连接。初始化错误可在下一次获取时重试。命令连接断开后由 redis-rs 重新建立连接，后续请求继续使用该客户端。发布失效通知的订阅连接独立建立。

本机 Docker 回归确认 32 个并发缓存句柄的 `CLIENT ID` 一致。通过控制连接关闭该 ID 后，同一缓存客户端恢复并返回新的 ID。全量 `mp-infra` Redis 单元测试通过 31 项，零失败及跳过。

```sh
scripts/migrate/test-env.sh run -- cargo test --locked -p mp-infra \
  --features redis-runtime --lib -- --include-ignored
```
