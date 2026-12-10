# CI/CD、发布、迁移与 feature flag

> 版本 v0.1 · 2026-10-29。feature 列表来自 `_conventions/ids-time-config.md` §4；迁移目录来自 `db/schema.md` §0；契约源来自 `api/catalog.md`。
> [搬: `.github/workflows/{rust.yml,frontend.yml,dd.yml}`、`crates/infra/migrations/src/{lock.rs,guard.rs,runner.rs,bootstrap.rs}`、`tools/ab-migrate`、`db/{roles.sql,rls.sql}`、`crates/backend/scripts/run-cargo-test-strict.sh`、`scripts/migrate/test-env.sh`] [参: `docs/agent-base/detailed-design/ops/cicd.md`、`adr/0018-config-layering-and-feature-flags.md`]。

## 1. 仓库布局（monorepo）

```text
mp-platform/
  crates/
    mp-server/            # 整体复制 crates/backend（D3），feature 门控
    infra/observability/  # [搬]
    infra/migrations/     # [搬] lock/guard/runner/bootstrap
  tools/mp-migrate/       # [搬: tools/ab-migrate] 改名
  db/
    migrations/0000_mp_platform … 0014_mp_file/{up,down}.sql, 0100_ab_im_*（条件）
    migrations.lock.json
    roles.sql  rls.sql
  sdk/
    core/                 # mp-sdk-core
    platforms/{android,ios,harmony,web}/
  web/apps/{developer,tenant,operations,website,account}/  web/packages/{shared,locales,console-sdk-adapter,…}/   # pnpm workspace
  contracts/catalog.json  # 由 docs/detailed-design/api/catalog.md 生成
  docs/product/permissions.json
  scripts/{gen-sdk.mjs,dd/*.mjs,migrate/test-env.sh,local/mp-db.sh}
  deploy/{local,observability,helm}/
  .github/workflows/{rust.yml,frontend.yml,sdk.yml,dd.yml,release.yml}
```

## 2. 分支与合并规则

| 规则 | 内容 |
|---|---|
| 主干 | `master`（受保护）；只接受 PR 合并（squash） |
| 分支名 | `feature/<task-id>-<slug>`、`fix/<slug>`、`release/<x.y>`；CI 对 `master` 与 `feature/**` push 运行 [搬: rust.yml `branches: [master, 'feature/**']`] |
| 审阅 | 1 人批准；改 `db/migrations/`、`roles.sql`、`rls.sql`、`contracts/`、`security/` 需 2 人（CODEOWNERS） |
| 必过检查 | §3 中标"阻断"的 job |
| 提交 | Conventional Commits；BugFix 记录 `BugFixIndex.md` |
| 流程 | OpenSpec SDD：`openspec/changes/<id>/` 提案 → 实现 → 归档 [参] |

## 3. CI 作业矩阵

| Job | 触发 | 命令 | 阻断 |
|---|---|---|---|
| `fmt` | 所有 PR | `cargo fmt --all -- --check` | 是（agent-base 为 report only，本项目改为阻断） |
| `clippy` | 所有 PR | `cargo clippy --workspace --all-targets -- -D warnings` | 是 |
| `test-default` | 所有 PR | 服务容器 PG17 + Redis 7 + MinIO；`scripts/migrate/run-tests.sh all`（pass A workspace + pass B 每测试独立库）；经 `run-cargo-test-strict.sh` 拒绝任何 "Skipping" 输出（退出码 86）[搬] | 是 |
| `test-features` | 所有 PR | `cargo check -p mp-server --all-features --all-targets`；`cargo test -p mp-server --features search-typesense`（Typesense 容器）；`--features analytics-duckdb`；`--features analytics-clickhouse`（ClickHouse 容器）；`--features im`（含 `0100+` 迁移） | 是 |
| `test-no-default` | 所有 PR | `cargo check -p mp-server --no-default-features --features diesel-backend` | 是 |
| `contract-pg17` | 所有 PR | `cargo test -p mp-server --test '*_postgres_contract_test'`（PG17 容器，RLS 已应用） | 是 |
| `scylla` | 改 `repository/` 或 `migrations` | `cargo check --features scylla-backend`；Scylla 契约测试 + `npm run check:storage-parity` [搬] | 是 |
| `migrations` | 改 `db/` | `mp-migrate check`（lock）+ expand-only 检查 + `up` 空库 + `up` 上一发布快照 + `roles.sql` + `rls.sql` 两次（幂等） | 是 |
| `deny` / `advisories` | 所有 PR | `cargo deny check`（禁 sqlx、sea-orm、openssl-sys；许可证白名单）；`cargo audit` [搬] | 是 |
| `secrets` | 所有 PR | gitleaks | 是 |
| `frontend` | 改 `web/**` | `pnpm install --frozen-lockfile` → `pnpm typecheck`（vue-tsc）→ `pnpm test:unit`（vitest）→ 每个应用 `pnpm -F @mp/<app> build` [搬: frontend.yml] | 是 |
| `sdk-core` | 改 `sdk/**` | `cargo test -p mp-sdk-core`（默认 feature）；`--features management`；`--features im,p2p-iroh,animation`（可选模块各一 job） | 是 |
| `sdk-wasm` | 同上 | `cargo check -p mp-sdk-wasm --target wasm32-unknown-unknown`；headless Chrome `wasm-bindgen-test` [搬: sdk-browser] | 是 |
| `sdk-android` | 同上 | `cargo ndk -t arm64-v8a -t x86_64 build`；UniFFI Kotlin 生成；`./gradlew :mp-sdk:assembleRelease :mp-sdk:test` | 是 |
| `sdk-ios` | 同上（macos-14） | `sdk/scripts/build-xcframework.sh --profile dev`；`swift build --package-path sdk/platforms/ios` [搬: sdk-apple] | 是 |
| `sdk-harmony` | 同上 | `cargo build --target aarch64-unknown-linux-ohos`（C ABI，D10）；NAPI 壳 `ohpm` 编译检查 | P6 起阻断 |
| `sdk-surface-matrix` | 同上 | `testing/strategy.md` §9 三组合 × native/wasm | 是 |
| `product-check` | 改 `catalog`/`permissions.json`/`web/**` | `node scripts/dd/product-check.mjs`：每个方法 ID 至少一个角色、每个前端 `v-auth` 码存在于 catalog、菜单路由有权限码 | 是 |
| `catalog-drift` | 所有 PR | `node scripts/gen-sdk.mjs --check`：从 `contracts/catalog.json` 再生成 Rust 路由骨架、`management` 方法、TS 类型、`permissions.json`、OpenAPI，与提交内容 diff 必须为空；`catalog.json` 与 `api/catalog.md` 双向一致 | 是 |
| `dd` | 改 `docs/**` | `npm run test:dd`（db / api / nfr / conventions 校验器）[搬: dd.yml] | 是 |
| `log-leak` | 所有 PR | 敏感语料注入 L1/L2，扫描日志 sink，命中 0 | 是 |
| `e2e` | 合并后 staging | Playwright（§`testing/strategy.md` §10） | 合并后，失败自动回滚 staging |

缓存：`Swatinem/rust-cache`、pnpm store；矩阵并行，PR 目标 ≤ 20 分钟（默认值）。

## 4. 发布流水线（`release.yml`）

| 步 | 内容 |
|---|---|
| 1 版本号 | 服务端 CalVer `YYYY.MM.N`；SDK SemVer（`sdk/core/Cargo.toml`）；`contract_release_id = <git sha 前 12>-<catalog.json sha256 前 8>` |
| 2 镜像 | 多阶段 Dockerfile：`rust:1.96` 构建（`--locked --release`）→ `gcr.io/distroless/cc` 运行，非 root；前端 `nginx:1.27-alpine` 静态镜像 ×5 |
| 3 签名 / SBOM | cosign keyless 签名；`cargo cyclonedx` + `syft` SBOM；provenance attestation |
| 4 SDK 产物 | Android AAR → Maven；iOS XCFramework → SPM 二进制；Harmony HAR → ohpm 私仓；Web `@mp/sdk-wasm`、`@mp/console-sdk`、`@mp/miniapp-sdk`、`@mp/server-sdk` → npm（`--provenance`） |
| 5 BOM | 镜像 digest、`contract_release_id`、迁移最大序号、`MIN_SDK_VERSION`、SDK 版本 → `release-bom.json` 随 GitHub Release |
| 6 部署 | staging 自动；production 手动批准 + 金丝雀（`ops/deployment.md` §11） |

列车：服务端每周二；SDK 每 4 周 minor；热修复随时（2 人批准）。

## 5. 环境晋级与冻结

`PR → master → staging（自动，E2E 绿）→ production（手动批准，金丝雀）`。晋级条件：staging 运行 ≥ 24h 无 SEV2；错误预算剩余 > 0（`nfr` §2），否则仅允许 `fix/` 分支发布。

## 6. 迁移工作流

### 6.1 命令（`tools/mp-migrate`，子命令同 `ab-migrate` [搬]）

```sh
mp-migrate bootstrap-local --admin-url postgres://postgres@127.0.0.1:25432/postgres --password local_dev_only
  # 仅本地：建库 mp_platform、登录角色 mp_migrate_local、mp_migrator；guard.rs 拒绝非本机 URL
mp-migrate up      --url $MIGRATOR_URL   # lock 门禁 → 嵌入迁移 → 记录
mp-migrate status  --url $MIGRATOR_URL   # applied / pending、mp_ 角色、RLS 表
mp-migrate check   --url $MIGRATOR_URL   # lock 门禁 + pending=0 + 每张表要么有 RLS 策略（tenant_id 或父表 EXISTS）要么在 docs/detailed-design/db/rls-exempt.json（schema §12）+ 连接角色非属主
mp-migrate reset-local --admin-url …     # 仅本地
mp-migrate grant-local-service --admin-url …  # 仅本地，up 之后：服务登录 mp_service_local 加入全部 mp_<d>_app、mp_<d>_worker、mp_ops_readonly（im 集另含 ab_im_app / ab_im_worker），从不加入 mp_migrator；部署环境由 IaC 授予同样的成员身份
psql "$MIGRATOR_URL" -v ON_ERROR_STOP=1 -f db/roles.sql
psql "$MIGRATOR_URL" -v ON_ERROR_STOP=1 -f db/rls.sql
```

### 6.2 规则

| 规则 | 内容 |
|---|---|
| lock 文件 | `db/migrations.lock.json` 记录 `up.sql`、`down.sql` 和可选 `metadata.toml` 的 SHA-256。已锁文件变更报 `Changed`，未锁文件报 `Unlocked`，锁内文件缺失报 `Missing`。新增迁移用 `node scripts/migrate/lock.mjs add` 写锁 |
| expand-only | 同一发布内只允许：`CREATE`、`ADD COLUMN`（可空或带默认）、`CREATE INDEX CONCURRENTLY`、新 CHECK `NOT VALID` + 后续 `VALIDATE`；禁止 `DROP`、`RENAME`、`ALTER TYPE`、`SET NOT NULL`（无默认）；CI 正则 + `pg_query` 解析检查 |
| contract 阶段 | 删除 / 重命名放到独立迁移，标 `-- contract`，需在应用不再引用后的下一个列车发布 |
| 回滚 | 不在生产执行 `down.sql`（只用于本地 / CI 验证可逆）；生产以前滚修复；不可逆迁移在 lock 中标 `irreversible` |
| 顺序 | `mp-migrate up` → `roles.sql` → `rls.sql`（两个 SQL 幂等，每次迁移后都跑） |
| 角色 | 迁移以 `mp_migrator` 执行（表 owner，绕过 RLS）；服务从不使用 migrator |
| 新表 | 必须 `tenant_id uuid NOT NULL`（自动纳入 RLS）、父表 EXISTS 策略，或在 `docs/detailed-design/db/rls-exempt.json` 登记（PR 描述写明理由）；`check` 全部校验 |
| 条件迁移 | `0100+_ab_im_*` 仅当构建启用 feature `im`：`embed_migrations!` 分两个集合，`up` 时按 `cfg!(feature = "im")` 选择；lock 文件统一记录 |
| 大表回填 | 回填放 worker 任务（每批 1000 行，`ids-time-config.md` §2），不放迁移事务 |
| 分区 | 分区由 `partition_maintainer` worker 预建；迁移只建父表与首批分区（月分区 3 个、`access_token` / `device_session` 日分区 8 个） |
| 测试 | 每个迁移附 `tests/migration_<seq>_contract_test.rs`：空库 up、上一快照 up、RLS 生效、`down` 可逆（若非 irreversible） |

已有表的并发索引使用独立迁移目录。`up.sql` 只写一条 `CREATE INDEX CONCURRENTLY`，`down.sql` 可用一条对应的 `DROP INDEX CONCURRENTLY`。同目录的 `metadata.toml` 写入 `run_in_transaction = false`，创建目录时一并锁定。普通迁移可省略这个文件并沿用事务执行。显式配置文件需包含一个布尔值设置。

Diesel 和本机迁移验证按该配置执行。`expand-only --base` 会检查事务配置或回滚 SQL 发生变化的迁移。并发创建失败时，重试前先检查 `pg_index.indisvalid`，确认并处理可能留下的无效索引。

`migrations` 作业分别验证核心和核心加 IM 的可逆链。配置 `MP_PREV_RELEASE_REF` 时，脚本在连接数据库前核对该快照已含迁移的 `up.sql`、`down.sql` 和事务配置，重建快照的迁移、角色授权和 RLS 后再执行增量升级。比较 schema 指纹时按授权项排序，保留全部授权及转授权内容。无上一发布引用时，从空库验证可逆链。临时库仅由成功创建它的本次执行清理。

### 6.3 生产执行

K8s `Job mp-migrate`（同镜像，`MP_ROLE` 不适用，入口 `mp-migrate`）在 Helm `pre-upgrade` hook 执行；失败中止发布；执行前自动打一次 PG 快照。

## 7. Feature 与配置开关

| 层 [参: agent-base ADR-0018] | 例 | 改动方式 |
|---|---|---|
| L0 编译期 cargo feature | `im`、`search-typesense`、`analytics-clickhouse`、`scylla-backend`、`otel` | 重建镜像；生产镜像固定 `diesel-backend,redis-cache,s3-storage,search-typesense,analytics-clickhouse,otel`（默认值），`im` 在 P7 加入 |
| L1 静态部署配置 | `MP_ROLE`、`*_BACKEND`、`HOST_SIGN_WINDOW_SECS` | 环境变量，滚动重启 |
| L2 动态平台配置 | `platform_settings`（`locales`、`min_sdk_version`、`manifest_schema_version`、`scope_catalog_revision`）、kill switch | `admin.system.settings`（审计，revision） |
| L3 租户 / 套餐 | `tenant_plan.*`、`tenant_settings.*` | 运营 / 租户控制台 |

规则：flag 不是授权；未启用 feature 的接口返回专用码（`SearchDisabled` 3500、`AnalyticsDisabled` 3600、`ImDisabled` 3800）而非 404 路由缺失；kill switch（`kill.dist.search`、`kill.webhook.delivery`、`kill.package.upload`、`kill.cdn`，存 `platform_settings`，`services/mp-server.md` §14.7）默认关 = 正常，开 = 拒绝新请求（`kill.cdn` 为切回源站签名 URL），生效 ≤ 30s（Redis 广播 + 30s revision 轮询）。

## 8. 兼容窗口在 CI 中的检查

| 对象 | 检查 | 失败 |
|---|---|---|
| HTTP API | `catalog.json` 对上一发布做破坏性 diff：删字段、改类型、删枚举值、删方法 | 阻断（只允许新 major） |
| 错误码 | 新码必须在 `error-codes.md` 与三份 `locales/*.toml` | 阻断 |
| 清单 schema | `schema_version` 字段只增不删；golden 清单 JSON 对 dimina 三端解析 fixture 通过 | 阻断 |
| SDK | `MIN_SDK_VERSION` 不得高于"最近 4 个 minor"的最旧版本（API §8） | 阻断 |
| 迁移 | 上一发布镜像跑在本次迁移后的 schema 上的冒烟测试（expand-only 验证） | 阻断 |
| 权限 | 删除方法 ID 前必须先在 `permissions.json` 标 `deprecated` 一个列车 | 阻断 |

## 9. PR 与发布检查清单

PR（模板 `.github/pull_request_template.md`）：
- [ ] RED 证据（失败输出）与 GREEN 全量输出贴在 PR（AI-TDD §2）
- [ ] 新 / 改接口已更新 `api/catalog.md` 并重新生成（`catalog-drift` 绿）
- [ ] 新表带 `tenant_id NOT NULL` 或登记 RLS 豁免；仓储契约测试含未设租户用例
- [ ] 新迁移已写锁；无 contract 类语句
- [ ] 新日志字段已分类（A/B/C/D）；凭据字段 `Secret<T>`
- [ ] 新指标 / 告警已登记 `ops/observability.md`
- [ ] 新限制值已登记 `nfr/slo-capacity-limits.md` §4 并标默认值

发布：
- [ ] `release-bom.json` 生成并签名
- [ ] staging 24h 无 SEV2，E2E 绿
- [ ] 迁移 Job 在 staging 成功、耗时记录
- [ ] 错误预算剩余 > 0 或已获豁免双签
- [ ] SDK 产物四端发布成功；`contract_release_id` 在 `/api/v1/version` 与 SDK 握手一致
- [ ] 回滚命令与上一镜像 digest 已写入发布单
