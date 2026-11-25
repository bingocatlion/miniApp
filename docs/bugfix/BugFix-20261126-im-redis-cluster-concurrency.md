# BF-20261126-22 IM Redis 集群节点更新并发

健康检查和分片分配会删除整个节点哈希，再用此前读取的快照重建。两个实例并行运行时，旧快照可能覆盖刚续报的心跳、删除新加入的节点或恢复已注销的节点。分配的分片与节点返回的所属分片也可能在快照覆盖后不一致。

- RED 用 Redis 8.12 的两条独立连接控制更新顺序。观察实例读取过期快照后，另一实例续报节点 20，再应用旧快照时读到节点 20 为 `Dead`，预期为 `Alive`。
- GREEN 中节点 20 保持 `Alive`，已注销节点 30 依然查不到，新加入节点 50 保留。只有确实过期的节点 40 报告 `Dead`。分片 2 新归属节点 20，节点详情和列表返回同一归属。
- 健康检查按 Redis 中的原始值比较和写入单个字段，只有更新成功才报告变更。心跳和状态修改最多尝试三次，每次读取最新记录。节点查询使用分片映射计算归属，分片分配只写分片哈希。已有节点记录继续可以读取。

本地复现命令使用独立 Redis 夹具。

```sh
python3 scripts/migrate/redis-topology-fixture.py --server redis-server -- \
  cargo test --locked -p mp-server --features im,redis-cache --lib \
  should_preserve_concurrent_node_changes_when_health_snapshot_is_stale \
  -- --ignored --test-threads=1
```
