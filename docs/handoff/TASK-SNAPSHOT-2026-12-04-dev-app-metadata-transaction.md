# 开发者小程序元数据写入事务验收

2026-12-04 完成 OpenSpec `mvp1-console-write-backend` 1.2。仓储在租户事务中解析应用公开 ID 或租户别名，检查活跃组织和 Editor、Admin 或 Owner 权限，并在更新前持有应用行锁。跨组织、跨租户和无足够权限的请求不会获取目标修订。

应用行只保存图标文件的内部 UUID。现有上传接口返回的公开 `file_id` 和已有的 UUID 均可作为输入，响应返回公开 `file_id`。校验流程在短事务中解析已完成的同租户上传，以实际 PNG 或 JPEG 编码头验证 512 KiB 上限及正方形最小边长 144 像素。写入时再次核对文件记录与通过校验的版本。类目配置使用 `platform_settings.categories` 的编码数组，数据库函数只返回指定编码是否存在。

## 本地验收

| 验证 | 结果 |
| --- | --- |
| 小程序元数据 PostgreSQL 合同 | 5 项通过。覆盖过期修订 3901、租户及组织隔离、角色门禁、同修订竞争、重复名称 3002、类目、PNG 和 JPEG 图标及遗漏字段保留。 |
| 文件仓储 PostgreSQL 合同 | 5 项通过。 |
| 发布快照 PostgreSQL 合同 | 4 项通过。 |
| 迁移锁及 CI 合同脚本 | 25 项通过，新增迁移的 up 与 down 均纳入锁。 |
| 新增类目函数反向与正向迁移 | 在本地 PG17 事务中执行 down 和 up，确认仅返回允许类目后回滚验证事务。 |
| 格式、生成物与 OpenSpec 严格验证 | 通过。 |

三个 TDD 红灯分别触发过期修订、并发写入和类目及图标的未实现桩。最终 14 项 PostgreSQL 合同均在本地 Docker PG17 上实际执行。元数据写入测试连接仅继承 `mp_miniapp_app`，校验数据由测试夹具初始化。

在隔离的本地 PostgreSQL 上设置 `TEST_DATABASE_URL` 后，可用下列命令复验。

```sh
cargo test --locked -p mp-server \
  --test dev_app_metadata_postgres_contract_test \
  --test file_repository_postgres_contract_test \
  --test release_snapshot_postgres_contract_test
```

HTTP 管理面入口、审计、搜索 outbox 及幂等回放由 1.3 验收。实际图标字节由 HTTP 服务在写事务前通过现有存储服务读取。当前阶段覆盖仓储和数据库合同。
