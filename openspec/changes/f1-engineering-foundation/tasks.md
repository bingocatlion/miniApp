# Tasks

## 1. 仓库骨架与研发规范（第 1 周，BE1）

- [x] 1.1 建 monorepo 骨架：根 `Cargo.toml` workspace（members 先含 `crates/mp-contract` 占位）、`rust-toolchain.toml`（1.96.0）、目录 `crates/`、`sdk/`、`web/apps/`、`web/packages/`、`db/`、`tools/`、`docs/adr/`、`docs/contracts/`、`scripts/`；验证：`cargo metadata --format-version 1` 成功，`node scripts/ci/layout-check.mjs` 输出全部目录存在
- [x] 1.2 建 pnpm workspace（`package.json`、`pnpm-workspace.yaml` 覆盖 `web/apps/*`、`web/packages/*`，Node 22、pnpm 10 引擎约束）；验证：`pnpm install --frozen-lockfile` 在空 workspace 成功
- [x] 1.3 搬 `AI-TDD.md`（参考仓库原文，改品牌与 Rust 示例路径），新增 `BugFixIndex.md` 模板与 `CONTRIBUTING.md`（分支命名、Conventional Commits、OpenSpec 流程）；验证：`node scripts/ci/doc-links.mjs` 检查三份文档内链接全部可达
- [x] 1.4 新增 `.github/pull_request_template.md`（`ops/cicd-and-migrations.md` §9 全部勾选项 + `## RED`、`## GREEN` 段）；验证：用模板创建的草稿 PR 渲染出全部段落
- [x] 1.5 新增 `CODEOWNERS`：`db/migrations/`、`db/roles.sql`、`db/rls.sql`、`docs/contracts/`、`docs/detailed-design/`、`docs/detailed-design/security/` 各指定负责人（2026-10-30 用户决定：当前只有 `@bingocatlion` 一人，团队扩充后补第二人）；验证：`gh api repos/{owner}/{repo}/codeowners/errors` 返回空数组
- [x] 1.6 建 `docs/adr/0000-template.md`（front-matter `status: proposed|accepted|superseded`、背景、决定、后果、影响的契约文件）与 `docs/adr/0004-adr-process.md`（契约变更只走 ADR；0001–0003 已被 2026-10-30 的契约 ADR 占用）；验证：`node scripts/ci/adr-lint.mjs` 对两份文件通过、对缺 `status` 的样例失败
- [x] 1.7 配置 `lefthook.yml` pre-commit（`cargo fmt --check`、gitleaks staged、`pnpm lint-staged`）；验证：`lefthook run pre-commit` 在故意未格式化的文件上失败

## 2. CI 基础作业（第 1–3 周，BE3）
- [ ] 2.1 编写 `rust.yml` 的 `fmt`、`clippy`（`-D warnings`，阻断）作业，对 `master` 与 `feature/**` push 及所有 PR 触发；验证：故意引入未使用变量的探针 PR 使 `clippy` 失败
  - 2026-12-04 使用 Rust 1.96.0 和隔离探针仓库执行工作流的 `cargo fmt` 与 `cargo clippy` 命令。原样例通过，两条命令中的 Clippy 在添加未使用变量后非零退出并报告该变量。远端探针待验收。[本地证据](../../../docs/handoff/TASK-SNAPSHOT-2026-12-04-f1-rust-gates.md)
- [x] 2.2 编写 `deny.toml`（以参考文件为底：删 `duckdb`/`clickhouse` ban，加 `openssl-sys`、`sea-orm` ban，保留 `sqlx`；许可证白名单；只允许 crates.io）与 `deny`、`advisories` 作业；验证：`cargo deny check` 在骨架上通过，加入依赖 `openssl-sys` 的探针 crate 时失败
- [x] 2.3 配置 gitleaks 自定义规则覆盖 `mpat_ mprt_ mpdv_ mpac_ mpcr_ hk_ mpmt_ mplt_ mps_ mphu_ whsec_` 前缀与 JWT，允许清单登记 `MP_SENTINEL_`；验证：fixture `tests/leak/fake_mps.txt` 被检出，`MP_SENTINEL_` 样例不被检出
- [x] 2.4 搬参考仓库的 `scripts/migrate/{test-env.sh,run-tests.sh}`（原路径）与 `run-cargo-test-strict.sh`（到 `scripts/test/`）（PG17、Redis 7、MinIO 随机端口，结束销毁；`Skipping` → 退出码 86）；验证：探针测试打印 `Skipping` 时 `scripts/test/run-cargo-test-strict.sh` 退出码为 86
- [x] 2.5 编写 `ignore-check`（拒绝无 `slow:` 理由的 `#[ignore]`）与 `test-default` 作业骨架（服务容器 PG17 + Redis 7 + MinIO）；验证：探针 `#[ignore]` 测试使 `ignore-check` 失败
- [ ] 2.6 编写编译矩阵作业 `test-features`、`test-no-default`、`contract-pg17`、`scylla`、`migrations` 与 `log-leak`（注入 `MP_SENTINEL_` 语料后扫描日志 sink）骨架，目标目录不存在时输出 `NOT_YET_PRESENT` 并成功（豁免清单仅 `crates/mp-server`、`sdk/core`、`web/apps/*`）；验证：在骨架仓库上全部作业绿且日志含 `NOT_YET_PRESENT`
- [ ] 2.7 编写 `coverage` 作业：`cargo llvm-cov` 按 diff 计算改动行覆盖率 ≥ 90%，上传报告；验证：探针 PR 新增 10 行仅覆盖 5 行时作业失败并列出未覆盖行
  - 2026-12-04 隔离探针仓库新增 10 行可执行 Rust。实际 llvm-cov 生成的 LCOV 在仅执行一半时得到 50.0%（5/10），门禁退出 1 并列出 5 个未覆盖行；相同 diff 全覆盖时通过。远端探针和 LCOV 上传待验收。[本地证据](../../../docs/handoff/TASK-SNAPSHOT-2026-12-04-f1-rust-gates.md)
- [x] 2.8 编写 `frontend.yml`：frozen 安装 → `pnpm typecheck` → `pnpm test:unit`（vitest 覆盖率阈值 70% 作用于 composables 与 store）→ 按 `web/apps/*` 动态矩阵 `pnpm -F @mp/<app> build`；验证：在空 `web/apps` 上作业成功，加入一个类型错误的探针包后失败
  - 2026-12-03 本地隔离检出复验。空 `web/apps` 的发现步骤输出 `apps=[]`，根检查与 207 项 Console SDK 测试通过。加入应用探针后矩阵发现 `probe`，冻结安装后实际 `typecheck` 命令以 `TS2322` 退出。 [前端质量门禁快照](../../../docs/handoff/TASK-SNAPSHOT-2026-12-03-f8-frontend-quality.md)
- [x] 2.9 编写 `sdk.yml`：`sdk-core`、`sdk-wasm`、`sdk-android`（cargo-ndk arm64-v8a + x86_64）、`sdk-ios`（macos-14）、`sdk-harmony`（`aarch64-unknown-linux-ohos`，`continue-on-error` 直到 f7 合入 NAPI 壳）、`sdk-static`（`rg -n 'block_on' sdk/` 命中即失败）；验证：探针文件含 `block_on` 时 `sdk-static` 失败
- [x] 2.10 编写 `brand-check`（`uakweb|UakWeb|agent-base|Agent Base`，允许清单 `scripts/ci/brand-allowlist.json`）与 `migration-p2p-check`（迁移目录中出现上游 public schema 的 P2P 迁移 `create_p2p_mailbox_items`、`create_p2p_peers` 即失败；ADR-0001 在 `ab_im` 下重建的 `ab_im_p2p` 迁移不受影响）脚本与作业；验证：探针字符串 `uakweb` 使作业失败
  - 2026-12-04 为 Wire2 兼容性夹具及前端依赖锁文件补齐逐文件例外，并在品牌作业执行仓库卫生回归。本机全仓扫描通过，新的夹具与 SDK 源码探针分别触发拦截。 [修复回执](../../../docs/bugfix/BugFix-20261204-wire2-brand-gate.md)
- [x] 2.11 编写 `dd.yml`：`scripts/dd/dd-check.mjs`（DD 内部引用一致：ADR 存在且已接受、方法 ID 在 catalog 中、错误码名与码一致；参考仓库的 `api/db/conventions-check` 校验 protobuf IDL、字段锁与 DD 内迁移，本项目无这些产物，其目录覆盖与幂等由 `gen-sdk.mjs --check` 承担）+ `mmdc` 渲染 `sequences/core-flows.md` 全部 Mermaid 图；验证：在当前冻结 DD 上作业绿，故意破坏一张图后失败
  - 2026-12-04 在本地按 `dd` 作业的两步复验。DD 引用检查通过，Mermaid CLI 11.4.2 生成 11 张可解析的 SVG。在隔离副本破坏首张图后，渲染器报告语法错误并退出 1。 [验收快照](../../../docs/handoff/TASK-SNAPSHOT-2026-12-04-f1-dd-diagrams.md)
- [ ] 2.12 编写 `branch-name`、`commitlint`、`pr-check`（`## RED`/`## GREEN` 非空；`fix` 标题须改 `BugFixIndex.md`）作业；验证：分支 `wip-x`、提交 `update stuff`、RED 段为空的三个探针 PR 分别失败
  - 2026-12-04 用隔离 Git 仓库和本地 PR 事件执行工作流的原命令。三项反例均退出 1，合法业务、修复和发布分支及有证据的 PR 描述通过。远端探针运行待验收。[本地证据](../../../docs/bugfix/BugFix-20261204-f1-pr-gates.md)
- [ ] 2.13 开启 `master` 分支保护：squash only、1 人批准、CODEOWNERS 生效、必过检查列表 = 本组全部阻断作业；验证：`gh api repos/{owner}/{repo}/branches/master/protection` 返回的 `required_status_checks.contexts` 包含全部作业名，直接 push 被拒

## 3. catalog 解析与 catalog.json（第 1–2 周，BE1）

- [x] 3.1 实现 `scripts/contract/parse-catalog.mjs` 表格解析：首列反引号 ID、顿号并列展开、`{dev,tenant,admin}` 展开、重复 ID 报行号；验证：`node --test scripts/contract/parse-catalog.test.mjs` 断言总数 262 与八个前缀计数、重复 ID 样例失败
- [x] 3.2 实现 HTTP 列解析：方法与路径按序配对、缺省方法继承、面前缀拼接、`—` → `http: null`、`auth.*` 的 `surfaces`（`auth.register` 仅 dev）；验证：单测覆盖 `dev.orgs.list/get`、`dev.members.*` 四路径、`auth.login` 三面、`open.authorizations.webhook_events` 无路由
- [x] 3.3 提取 `roles[]`、`idempotent`、`paginated`、`revisioned`（规则见 design Decision 3）；验证：单测断言 `dev.releases.create` 为 `idempotent && revisioned`、`dev.apps.list` 为 `paginated`、`tenant.host_apps.list` 角色为 TenantHostAdmin+
- [x] 3.4 实现载荷记法解析为宽松 schema（`?`、`[]`、嵌套 `{}`、`→` 响应、整数字段白名单、无法解析处 `x-loose: true`）；验证：golden 测试 `scripts/contract/__golden__/schemas.json` 与 20 个代表方法逐字一致
- [x] 3.5 输出规范化 `docs/contracts/catalog.json`（键排序、稳定换行）并计算 `contract_hash`（规范化内容 sha256 前 8 位，写入 catalog.json 与产物头部）；新增 `scripts/contract/release-id.mjs` 在构建时组合 `contract_release_id = <sha12>-<contract_hash>`（design D10）；验证：连续生成两次 sha256 相同、`contract_hash` 匹配 `^[0-9a-f]{8}$`，有提交时 release-id 输出匹配 `^[0-9a-f]{12}-[0-9a-f]{8}$`、无提交时非零退出
- [x] 3.6 实现 md ↔ json 双向一致校验；验证：单测分别在 json 多一个 ID、md 多一个 ID 时以非零码退出并输出该 ID

## 4. 生成器产物与校验（第 2–4 周，BE1；G1 前须完成 4.1、4.2、4.6–4.10、4.12，4.3–4.5、4.11、4.13 可在第 4 周完成）
- [x] 4.1 生成 `crates/mp-contract`：每方法标记类型实现 `MethodSpec`、请求 / 响应 DTO（`<Ns><Resource><Verb>Request/Response`，snake_case）、`perm::*` 常量；`server` feature 才引入 actix；验证：`cargo check -p mp-contract` 与 `cargo check -p mp-contract --features server` 通过，计数测试断言 MethodSpec 数 = 方法 × 面数
- [x] 4.2 生成每面 handler trait 族 `Handle<M>` 与挂载辅助 `mount::<M,H>()`（向进程内路由注册表登记方法 ID），未挂载方法不注册路由；验证：`crates/mp-contract/tests/mount_test.rs` 中只挂载 `auth.login` 的测试 App 对 `POST /api/v1/dev/orgs` 返回 404
- [x] 4.3 生成 `sdk/core/src/management/generated/{dev,tenant,ops}.rs`（`management-dev/-tenant/-ops` feature 门控，`auth.*` 每命名空间一份，`admin.*` → `ops`）；验证：`cargo check -p mp-sdk-core --features management` 通过（依赖：f6 任务 1.1（mp-sdk-core crate 骨架）；骨架未到时以 `crates/mp-contract/examples/sdk_stub` 编译验证）
- [x] 4.4 生成 `sdk/console-sdk/src/generated/{types,dev,tenant,ops,permissions,error-codes}.ts`、TS 回退客户端 `sdk/console-sdk/src/fallback/management.ts` 与 `web/packages/shared/src/perm-codes.ts`（路径按 `docs/detailed-design/sdk/console-sdk.md` §1；`x-loose` 字段为 `unknown`）；验证：`pnpm -F @mp/console-sdk typecheck` 通过（依赖：f8 任务 1.5（console-sdk 包骨架）；未到时用生成器自带的 `tsc --noEmit` 校验目录）
- [x] 4.5 生成 `docs/contracts/openapi.json`（OpenAPI 3.1，每“方法 × 面”一个 operation，`operationId` 规则见 design Decision 6）；验证：`npx @redocly/cli lint docs/contracts/openapi.json` 零错误，operation 数 + `x-shared-methods` 数 = 方法 × 面数（ADR-0005 共用路由）
  - 2026-12-04 本地验收。Redocly CLI 2.87.0 为 0 错误、332 警告。逐个核对方法和 API 面，282 个 operation 加 1 个共用方法正好等于 283 条有路由的展开记录。凭据声明及共用表单分支的回归通过。[缺陷与复验](../../../docs/bugfix/BugFix-20261204-openapi-security.md)
- [x] 4.6 解析 `_conventions/error-codes.md` 生成 `docs/contracts/error-codes.json`（码、名、HTTP、可重试、i18n key、保留段）；验证：单测断言含 3404、3419、1206，9000–9099 与 9100–9199 标为保留，码无重复
- [x] 4.7 生成 / 校验 `docs/product/permissions.json`：dev / tenant 120 条以附录 A 骨架为初值，`admin.*` 与非 Casbin 面条目由生成器写入，`catalogVersion` = `contract_hash`（design D10）；验证：`node scripts/dd/product-check.mjs` 通过；删除一条 dev 方法或清空某方法 `roles` 时失败
- [ ] 4.8 生成覆盖率报告 `contracts/coverage.json` 与 Markdown 摘要（`implemented | unimplemented | no_route`，已实现集合读自 `mp-server routes --json`，缺省读空集合）；验证：当前报告为 `implemented=0, unimplemented=261, no_route=1`，CI 产物中可下载
- [ ] 4.9 实现 `gen-sdk.mjs --check` 与 `catalog-drift` 作业（两段都重跑并 diff）；验证：手改一个生成 TS 文件的探针 PR 使作业失败并列出该文件
  - 2026-12-04 在隔离检出运行 `gen-sdk.mjs --check`。原始生成物一致，修改 `sdk/console-sdk/src/generated/permissions.ts` 后命令退出 1 并报告该路径。远端探针运行待验收。
- [x] 4.10 实现路由 / 权限码集合外检查：服务端路由清单（除健康、`/metrics`、`/api/v1/version`）与前端 `v-auth` 码必须属于 catalog；验证：探针 `v-auth="'dev.apps.clone'"` 使 `product-check` 失败
- [x] 4.11 实现对上一发布 `catalog.json` 的破坏性 diff（删字段、改类型、删枚举、删方法；删方法需 `deprecated` 一个列车），基线取 G1 时的 `catalog.json`；验证：fixture 删除 `dev.apps.get` 响应字段时失败，新增可选字段时通过
- [ ] 4.12 实现 `adr-check`（受控路径改动需新增或引用 `status: accepted` 的 ADR）；验证：只改 catalog.md 的探针 PR 失败，附 ADR 的探针 PR 通过
  - 2026-12-04 本地 PR 事件复验。只改 catalog，或改 catalog 和一份已有 ADR 但不引用，均失败。引用已有 accepted ADR 或新增 accepted ADR 时通过。远端探针运行待验收。[本地证据](../../../docs/bugfix/BugFix-20261204-f1-pr-gates.md)
- [x] 4.13 生成 `crates/mp-contract/tests/catalog_contract_test.rs` 骨架（CT-29）：对未挂载方法断言 404 / 1002，对已挂载方法预留“无角色 → 1103”“aud 交叉 → 1102”用例（后两类由 f3 填充认证夹具）；验证：`cargo test -p mp-contract --test catalog_contract_test` 通过，262 个方法均有用例

## 5. 闸口 G1（第 3 周，BE1）
- [ ] 5.1 G1 检查：主干上 `catalog-drift`、`product-check`、`adr-check`、`dd`、`fmt`、`clippy`、`deny`、`secrets` 全绿，覆盖率报告产物存在且合计 262；验证：在 `docs/gates/G1-f1.md` 记录对应 CI 运行链接与报告摘要，并由 BE2 复核签字
- [x] 5.2 向 f2、f6、f8 交付生成物使用说明（`docs/contracts/README.md`：如何 `impl Handle<M>` + `mount`、如何引用 `PERM`、如何重新生成）；验证：f2 在 `mp-server` 中以 `mount` 挂载 `/api/v1/version` 以外的首个方法后，覆盖率报告 implemented 计数变为 1（依赖：f2 任务 5.10）
  - 2026-12-04 本地验收。从 `mp-server routes --json` 选取实际挂载的单面方法 `public.locales.get`，用覆盖率脚本复验空集合 `0/261/1` → 单方法 `1/260/1`，合计 262。Actix 单路由挂载回归和生成物漂移检查通过。复现命令见 [接入指南](../../../docs/contracts/README.md)。

## 6. F 退出复核（第 14 周，BE1）

- [ ] 6.1 复核 F 退出标准第 4 条：`catalog-drift` 绿；`mp-contract` 中 262 个方法 ID 都有 handler trait 与 DTO，`mp-sdk-core::management` 有对应方法；`catalog_contract_test` 中全部未实现方法 404；覆盖率报告进 CI；验证：在 `docs/gates/G4-f1.md` 记录 CI 运行链接、各计数与未实现清单
- [ ] 6.2 移除 F 期间的 `NOT_YET_PRESENT` 豁免中剩余的 `sdk/core` 与 `web/apps/*` 两项（`crates/mp-server` 已在 f2 任务 8.1 移除），`sdk-harmony` 改为阻断（依赖：f7 任务 10.5（Harmony NAPI 壳合入））；验证：workflow 文件中不再含 `NOT_YET_PRESENT`，`sdk-harmony` 无 `continue-on-error`
  - 2026-12-05 移除 SDK core、WASM 和平台前端的源码缺失豁免。真实 workflow shell 在缺少前端包清单的 Git 夹具中退出 1，完整清单正常生成构建矩阵。SDK 两个作业的检查步骤传播 Cargo 失败。CI 脚本测试 53 项通过。Harmony 作业转为阻断仍依赖 F7 10.5 的 HAR 和设备工具链工作流。 [阶段回执](../../../docs/handoff/TASK-SNAPSHOT-2026-12-05-f1-source-gates.md)

## Workflow follow-up

延后记录（2026-10-30 用户决定：暂不处理 GitHub Actions 计费，以后升级 Pro 时一并完成）。以下任务的实现已提交，仅缺在 GitHub 上的验证，保持未勾选：

- 需要 Actions 运行（账号计费失败，作业不启动）：2.1、2.6、2.7、2.8、2.12、4.8、4.9、4.12、5.1。
- 需要 GitHub Pro 或公开仓库（私有仓库不能开分支保护）：2.13。
- 依赖其他 change 或第 14 周：6.1、6.2。
- 4 个工作流已手动停用；恢复：`for w in rust frontend sdk dd; do gh workflow enable "$w"; done`，随后推送一次触发全量 CI。
