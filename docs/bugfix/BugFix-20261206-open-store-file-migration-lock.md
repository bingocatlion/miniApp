# Open Store 与 Open File 迁移锁登记

本机独立 IM 网关的容量复测在建库时失败。迁移器报告 `Lock(Unlocked("core/2026-12-05-000100_0100_open_store_sync/up.sql"))`，流程还没启动 Auth 或 Wire2。相同源码运行 `node scripts/migrate/lock.mjs check`，定位到 Open Store 0100、Open File 0101 的四份正向和回退 SQL 均缺少哈希登记。

使用 `node scripts/migrate/lock.mjs add` 登记四个已有文件。锁清单共核对 280 份 SQL，原有哈希及两条迁移的 SQL 字节保持原样。只依次用 `psql` 执行 SQL 的夹具无法覆盖迁移器的嵌入锁校验。涉及服务启动的验收使用生产迁移器，或使用调用同一迁移库的 Docker 合同。

```sh
node scripts/migrate/lock.mjs check
node --test scripts/migrate/lock.test.mjs
cargo test --locked -p mp-migrations --features im --test migration_lock_contract_test
```

本机 PostgreSQL 17.12 的 Open File 签名读取、Open Store 同步和独立网关三项合同通过。独立网关使用嵌入式迁移库对全新数据库执行 core 和 IM 迁移，再启动 Auth，建立两条 Wire2 认证连接并验证三条消息到达。客户端退出后设备登记归零。
