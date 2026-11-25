# BF-20261126-21 IM 集群 Redis 部署命名空间

多个 IM 部署共用 Redis 时，原默认注册表统一写入 `mp:cluster:nodes` 和 `mp:cluster:shards`。平台的 `REDIS_KEY_PREFIX` 对这两个键未生效。

- RED 使用 Redis 8.12 启动独立节点进程。节点 20 属于第二命名空间，实际读到了 `[10, 11, 20]`。
- GREEN 通过平台键空间解析 `mp:im:cluster`，对同一物理前缀追加 `:nodes` 和 `:shards`。同一部署的两个进程均可共享注册表，其他部署各自拥有独立的节点和分片键。显式 `CLUSTER_REDIS_PREFIX` 仍对应原物理键。

使用本地 Redis 拓扑夹具运行这项验收。

```sh
python3 scripts/migrate/redis-topology-fixture.py --server redis-server -- \
  cargo test --locked -p mp-server --features im,redis-cache \
  --test cluster_redis_runtime_contract_test -- --nocapture --test-threads=1
```
