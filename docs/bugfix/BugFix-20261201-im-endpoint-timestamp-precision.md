# PostgreSQL 设备令牌端点返回持久化精度

Linux AMD64 镜像验收在比较另一租户的完整端点时失败。登记返回的时间戳带纳秒，经 PostgreSQL `TIMESTAMPTZ` 回读后只有微秒。日志中的端点版本、归属和加密材料均一致。 [镜像验收](https://github.com/bingocatlion/miniApp/actions/runs/46546171272)

登记、换绑和重新加密现在先将服务端时间统一到微秒，再用同一值写入端点和 outbox。返回对象使用同一时间戳。重新加密继续保留原始创建时间。

单元测试使用固定的纳秒时间。实库合同核对受限角色登记、重新加密回读及创建时间保留。双网关合同继续比较完整的跨租户端点。 [实库合同](../../crates/mp-server/tests/device_token_endpoint_repository_postgres_contract_test.rs)

修复版 `1a5b259d` 在实际 Linux AMD64 双容器上通过完整端点比较。回执记录六条目标事件已确认，另一租户的端点及待派发事件均保留。生产 Dockerfile 生成的同一镜像也通过就绪权限与停机检查。 [修复版回执](https://github.com/bingocatlion/miniApp/actions/runs/46550477619)
