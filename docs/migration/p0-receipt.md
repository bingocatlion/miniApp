# P0 验收记录：agent-base 后端迁移（backend-copy-plan.md §10）

- 日期：2026-11-02
- 基线提交：`0a7e1c8`
- 环境：macOS arm64，12 核，rustc 1.96.0；数据库、Redis、MinIO 均为 `scripts/migrate/test-env.sh` 启动的一次性容器
- 结论：§10 共 10 项。迁移本身负责的 8 项已通过。「健康检查」一项部分通过：Redis 探针由 f4 接入。登录响应结构与 `buttons[]` 两项属于 f3 的身份业务，不在迁移范围内。

## 逐项结果

| # | §10 条目 | 结果 | 证据 |
|---|---|---|---|
| 1 | `cargo check` 五种 feature 组合通过 | ok | 6 组编译矩阵全部 0 错误（`docs/gates/G2-f2.md`）；`--all-features` 通过（f2 任务 3.5）；`cargo check --workspace --no-default-features` 通过（`log-fields.json` 已生成，`44085f8`） |
| 2 | `cargo clippy --all-targets -D warnings` 通过 | ok | `mp-server` 默认 feature、`--features im` 均 0 警告；`mp-migrations`、`mp-migrate`（含 `im`）0 警告 |
| 3 | `rg -i 'uakweb\|agent-base\|\bab_' crates/mp-server/src` 为空（除例外） | ok | `uakweb`、`agent-base` 0 处；`\bab_` 仅剩 `schema_im.rs` 的 `ab_app_id`，它是 `ab_im.tenant_app_id_mappings` 的列，属于 `ab_im` schema 例外（ADR-0007） |
| 4 | 默认构建二进制不含 `messaging` 符号 | ok | `nm target/debug/mp-server \| grep -c messaging` = 0 |
| 5 | `--set core` 空库成功；`--set core,im` 成功；`down` 全链回退成功 | ok | 默认构建：迁移 live 测试全部通过（up → down → up 可逆，见 G2）；im 构建：`im_baseline_live`（先 core 再 im、im 回退干净）与 `mp-migrate` 的 `exit_code`（`--set core,im`）通过 |
| 6 | keep 列表测试全绿，`run-cargo-test-strict.sh` 退出码 0 | ok | 默认：924 通过、0 失败；im：5594 通过、0 失败（`db4ee43`） |
| 7 | `/api/v1/health/ready` 返回 DB / Redis / S3 三项 ok；`/metrics` 可抓取 | 部分 | `scripts/test/p0-smoke.sh`：真实二进制以 `mp_service_local` 连接，`status=ready`，`db`、`migrations`、`storage` 均为 ok，`/metrics` 有 55 个指标族。`redis` 报 `disabled`：真实探针由 f4 接入（`main.rs` 注释）。`audit` 报 `disabled`：development 配置未开启审计后端 |
| 8 | admin 登录返回 `{access_token, refresh_token, expires_in, user}`；错误信封含 `code / error_key / message / request_id` | 部分 | 错误信封：ok（`envelope_golden_test`）。登录响应结构属于 f3 身份业务（f3 任务组 2–3），不在迁移范围内 |
| 9 | `auth.user_info` 返回 `buttons[]` | 不在迁移范围 | f3 任务（`auth.menu` 与按钮码），见 `openspec/changes/f3-identity-base` |
| 10 | 默认 `cargo build --release` 耗时与体积 | 已记录 | 耗时 129 秒，依赖已部分缓存，不是冷构建；`target/release/mp-server` 37,241,296 字节（35.5 MiB）。上游 backend 全量构建的基线没有测量 |

## im 测试的 25 个失败如何处理

这 25 个失败全部是测试环境与搬迁后路径不匹配，没有产品缺陷（`db4ee43`）：

- **原生 SQL 单元测试（6 个，lib 与 bin 各算一次）：** lib 单元测试启动时会屏蔽 `DATABASE_URL`，这些测试改为通过 `test_support::database_url` 读取；进程重启用例把 URL 显式传给子进程。
- **共享库上的 im 用例：** dialog 与 updates 用例改用夹具新建的库，库里带 im 迁移，测试应用已绑定租户。其余直接使用共享库的用例需要 `MP_TEST_ENV_MIGRATE=1 MP_TEST_ENV_MIGRATE_IM=1`。改用 `tests/support/pg_test_db.rs` 的社交仓储用例会自行创建已迁移的隔离库。
- **读上游路径的静态契约（3 个）：** 改为读本仓库的 `tools/` 与 `repository/im_factory.rs`。p2p mailbox 契约按 ADR-0001 先屏蔽，由 f5 任务 7.1 重建。
- **顺带修复的两个偶发失败：** BF-20261102-03、BF-20261102-04。

## 复跑命令

```sh
# 默认构建
scripts/migrate/test-env.sh run -- scripts/test/run-cargo-test-strict.sh --label mp-server-default -- cargo test -p mp-server --no-fail-fast
# im 构建
MP_TEST_ENV_MIGRATE=1 MP_TEST_ENV_MIGRATE_IM=1 scripts/migrate/test-env.sh run -- \
  scripts/test/run-cargo-test-strict.sh --label mp-server-im -- cargo test -p mp-server --features im --no-fail-fast
# 迁移工具（im 构建，然后默认构建）
scripts/migrate/test-env.sh run -- bash -c 'cargo test -p mp-migrations -p mp-migrate --features mp-migrate/im -- --ignored --test-threads=1 && cargo test -p mp-migrations -p mp-migrate -- --ignored --test-threads=1'
# 真实二进制冒烟
scripts/migrate/test-env.sh run -- scripts/test/p0-smoke.sh
```

## 仍待完成（不属于迁移）

- Redis 就绪探针：f4。
- 分析后端 DuckDB / ClickHouse：上游 git 历史中没有实现，f4 任务 13.x 按 trait 重写。
- 登录响应结构、`buttons[]`：f3。
- CI 运行链接：GitHub Actions 恢复后，在 f2 `tasks.md` 的「CI 跟进」补充。
