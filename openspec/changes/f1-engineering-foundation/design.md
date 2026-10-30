# Design

## Context

- 动机与范围见 `proposal.md`；行为契约见 `specs/engineering/api-contract-catalog/spec.md` 与 `specs/engineering/ci-quality-gates/spec.md`。
- 单源：`docs/detailed-design/api/catalog.md`（R47 已把简写全部展开，按本设计的展开规则解析得 262 个方法 ID：admin 82、tenant 68、dev 52、oauth 17、open 17、auth 12、dist 10、public 4）。catalog 的“载荷”列是半结构化文本（`{a, b?, c[]}`），不是 JSON Schema。
- 生成器的输入输出规范已在 `sdk/console-sdk.md` §3 定义（命名、命名空间、`auth.*` 每面一份、`Page<T>`）；CI 作业表与分支规则在 `ops/cicd-and-migrations.md` §2、§3、§8、§9；权限清单格式在 `product/user-stories.md` 附录 A；测试纪律在 `testing/strategy.md` §1–§2。
- 参考实现（只读）：`agent-code-platform/.github/workflows/{rust,frontend,dd}.yml`、`deny.toml`、`lefthook.yml`、`AI-TDD.md`、`scripts/dd/*.mjs`（`api-check.mjs`、`db-check.mjs`、`conventions-check.mjs`、`gen-permissions-appendix.mjs`）、`scripts/migrate/{test-env.sh,run-tests.sh}`、`crates/backend/scripts/run-cargo-test-strict.sh`、`frontend/packages/api-client/scripts/gen-api.mjs`。
- 本 change 在第 1–3 周交付，此时 `mp-server`（f2，第 2 周起）、`mp-sdk-core`（f6）、`web/*`（f8）都还在起步：生成器与 CI 必须能先在空骨架上运行，再随各 change 落地逐步变为真正的门禁。

## Goals / Non-Goals

**Goals:**
- 第 3 周（G1）前：生成器对 262 个方法 ID 产出全部派生物，`catalog-drift`、`product-check`、`adr-check` 在主干为绿，覆盖率报告进 CI。
- 第 2 周前：fmt、clippy、deny、secrets、测试运行器、编译矩阵等作业在骨架仓库上可运行，后续 change 只需“填内容”而不是“建流水线”。
- 生成物对 Rust、TS 两侧都是确定性输出，可用 `--check` 做逐字节比对。

**Non-Goals:**
- 不实现任何业务 handler；不写 `release.yml` 发布流水线（MVP 阶段再做，本 change 只计算 `contract_release_id`）。
- 不为 catalog 载荷补充精确类型（见 Decisions 4 与 Open Questions）。
- 不建 e2e（Playwright）作业的内容，f8 负责；本 change 只预留 job 名。

## Decisions

### 1. 仓库布局以 proposal 为准：`web/apps` + `web/packages`
`ops/cicd-and-migrations.md` §1 画的是 `web/{developer,tenant,operations,…}` 平铺；proposal 与 f8 采用 soybean v2.3 的 pnpm monorepo 习惯 `web/apps/*` + `web/packages/*`。两者只差一层目录，选后者，`frontend` 作业按 `web/apps/*` 动态生成矩阵。DD 布局图在下一次 ADR 时同步，不影响任何契约。
- 备选：照抄 cicd 平铺布局。否决原因：与 soybean 的 `packages/*` 结构冲突，f8 需要额外改造。

### 2. 生成器用 Node（`scripts/gen-sdk.mjs`），两段式：md → `catalog.json` → 产物
第一段 `parse-catalog` 只做 Markdown 表格解析与展开，产出规范化 `catalog.json`；第二段从 `catalog.json` 生成 Rust / TS / OpenAPI / 权限。`--check` 两段都跑并比对。
- 理由：catalog 解析规则（顿号、`{dev,tenant,admin}` 展开、`—` 无路由、`auth.*` 多面）集中在一处，可以单测；第二段的输入是结构化 JSON，后续若把单源迁到 JSON 只需删第一段。参考 `agent-code-platform/scripts/dd/api-check.mjs` 的表格解析与 `frontend/packages/api-client/scripts/gen-api.mjs` 的代码输出方式。
- 备选：Rust `build.rs` 生成。否决：前端与 SDK 都要用，且 CI 的 `product-check` 已是 Node；Rust 宏方式也无法生成 TS。

### 3. 展开与映射规则（写入解析器单测）
- 首列多个反引号 ID 与 HTTP 列多个路径按顺序配对；HTTP 列路径数少于 ID 数时，缺省路径沿用同一方法与前一路径（如 `GET /orgs`、`/orgs/{org}` 中第二项继承 `GET`）；无法配对即失败。
- `{dev,tenant,admin}.x.y` 展开为三条，路径挂各自面前缀。
- `auth.*` 保持一个方法 ID，`surfaces` 为三面（`auth.register` 只 dev），由派生阶段每面各出一份路由与 SDK 方法。覆盖率按方法 ID 计（262），派生物计数按“方法 × 面”计。
- HTTP 列为 `—` → `http: null`，只生成类型与权限码。
- 面前缀：public `/api/v1/public`、dev/tenant/admin `/api/v1/{dev,tenant,admin}`、dist `/v1/dist`、oauth `/oauth2` 或 `/.well-known`（路径自带）、open `/v1/open`。
- `paginated`：载荷或说明含“分页”或返回 `items[]`+`next_cursor`；`revisioned`：载荷含 `expected_revision`；`idempotent`：幂等列为 `✓`，或非控制台面的 `POST/PUT/PATCH/DELETE`（控制台以外各面按 `api-conventions.md` §4 同样接受 `request_id`）。

### 4. 载荷解析为“宽松类型”，不在本 change 定精确类型
载荷记法 `{a, b?, c[], d{e,f}}` 解析为：`a: string`、`b?: string`（Rust `Option<String>`）、`c: string[]`、`d: object{e,f}`；带 `_id`/`_ref` 的字段为 string；`expected_revision`、`ratio`、`size`、`*_count`、`page*`、`limit` 等按名字白名单映射为整数；`→` 之后为响应；无法解析的部分落为 `serde_json::Value` / `unknown` 并在 `catalog.json` 中加 `x-loose: true`。
- 理由：DD 冻结且没有字段类型表；在 G1 前要 262 个 DTO 可编译。精确类型留给各 MVP 实现该方法时以 ADR 补进 catalog（`x-loose` 计数纳入覆盖率报告，便于跟踪）。
- 备选：手写 JSON Schema 覆盖层。否决：等于在单源旁再造一份契约，违背“单源”。

### 5. 服务端产物放在独立 crate `crates/mp-contract`
内容：每个方法 ID 一个标记类型实现 `MethodSpec { ID, METHOD, PATH, SURFACES, IDEMPOTENT, Req, Resp }`；每个面一个 handler trait 族 `Handle<M: MethodSpec>`；请求 / 响应 DTO；权限码常量 `perm::*`；挂载辅助 `mount::<M, H>(cfg, handler)` 同时向进程内路由注册表登记方法 ID。`mp-server` 依赖它，只对已实现的方法调用 `mount`。覆盖率报告由 `mp-server routes --json`（f2 提供的子命令，第 3 周前用测试二进制替代）输出已挂载 ID，与 `catalog.json` 求差得到。
- 理由：f1 第 2 周就要能编译生成物，而 `mp-server` 同周才复制完成；独立 crate 让 f2/f3/MVP 只需 `impl Handle<…>` + `mount`。未挂载 → 走 actix `default_service`，由 f2 的信封处理返回 404 / 1002。
- 备选：生成进 `mp-server/src/generated`。否决：与 32.5 万行复制同周落地，冲突大；DTO 还要被 SDK 复用。

### 6. SDK 与前端产物位置
- `sdk/core/src/management/generated/{dev,tenant,ops}.rs`，分别受 `management-dev/-tenant/-ops` feature 门控（`ids-time-config.md` §4），复用 `mp-contract` 的 DTO（`mp-contract` 不依赖 actix，只在 `server` feature 下引入 actix 类型）。
- `web/packages/console-sdk/src/generated/{types,dev,tenant,ops,permissions,error-codes}.ts`（`sdk/console-sdk.md` §1 目录）与 `web/packages/shared/src/perm-codes.ts`（`frontend/consoles.md` §6.4）。
- OpenAPI 3.1：`docs/contracts/openapi.json`，每个“方法 × 面”一个 operation，`operationId` = 方法 ID（多面时加 `.dev/.tenant/.admin` 后缀）。OpenAPI 不允许同一路径与方法有两个 operation：ADR-0005 允许 `oauth.*` 共用路由（`oauth.token` 与 `oauth.token.device` 共用 `POST /oauth2/token`），共用者并入首个 operation 的 `x-shared-methods`，请求体为 `oneOf`。
- 错误码：同时解析 `_conventions/error-codes.md` 生成 `docs/contracts/error-codes.json`，供 TS `error-codes.ts`、f2 的 `ErrorCode` 枚举一致性测试与 i18n 三语校验共用。

### 7. `permissions.json`：dev / tenant 手写受校验，admin 生成
按 `product/user-stories.md` 附录 A：dev / tenant 120 条以附录 A 骨架为初值提交，`product-check` 校验键集合与角色映射；`admin.*` 82 条及 `auth/public/dist/oauth/open` 的占位条目由生成器写入，`--check` 防手改。`catalogVersion` 写 `contract_release_id`。

### 8. CI 作业拆分与“先空后满”
沿用参考仓库三条 workflow 并加 `sdk.yml`：`rust.yml`（fmt、clippy、test-default、test-features、test-no-default、contract-pg17、migrations、deny、advisories、coverage、brand-check）、`frontend.yml`、`sdk.yml`（sdk-core、sdk-wasm、sdk-android、sdk-ios、sdk-harmony、sdk-static）、`dd.yml`（dd、catalog-drift、product-check、adr-check、pr-check、branch-name、commitlint、secrets）。各作业用 `paths` 过滤；对尚不存在的目标（如 `crates/mp-server` 尚未复制），作业检测到目录不存在时输出 `NOT_YET_PRESENT` 并成功，存在后自动生效——这一行为只在 F 期间存在，G2 时由 f2 删除豁免（f2 任务 8.1）。
- 参考 `rust.yml` 的 fmt / clippy 为 report only，本项目改为阻断（cicd §3）。
- `deny.toml` 以参考文件为底：删掉对 `duckdb`、`clickhouse` 的 ban（D4 恢复分析后端），新增 `openssl-sys`、`sea-orm` 的 ban，保留 `sqlx`。

### 9. `adr-check` 与 `pr-check` 的判定
`adr-check`：PR diff 触及受控路径（catalog.md、`_conventions/`、`db/schema.md`、`db/state-machines.md`、`docs/contracts/**`）时，要求 diff 中新增 `docs/adr/NNNN-*.md`（front-matter `status: accepted`）或 PR 描述引用已存在的 ADR 文件。`pr-check` 解析 PR 模板中的 `## RED`、`## GREEN` 段非空。均为 Node 脚本，读 `GITHUB_EVENT_PATH`。

### 10. 提交物只含内容哈希，发布 ID 在构建时组合（2026-10-30 用户决定）
原规格要求把 git HEAD sha 写进提交的生成物，但提交本身产生新 HEAD，`--check` 重新生成时 sha 必然不同，漂移检查会在每次提交后失败。改为：生成物与 `catalog.json` 只写 `contract_hash`（内容 sha256 前 8 位），`contract_release_id = <sha12>-<contract_hash>` 由 `scripts/contract/release-id.mjs` 在构建与发布时计算，经 `/api/v1/version` 与 SDK 握手报告。`permissions.json` 的 `catalogVersion` 写 `contract_hash`。
- 备选：生成物含 sha、漂移检查忽略该行。否决：每次提交都改生成物，检查要维护忽略规则，更脆。

## Risks / Trade-offs

- [catalog 表格写法不规整导致解析歧义] → 解析器对每行做“ID 数 = 路径数（或可继承）”断言，失败即报行号；第 1 周跑一次全量解析，把发现的歧义以 ADR 修订 catalog.md，不在解析器里写特例。
- [宽松类型 DTO 让 SDK 调用方缺类型保护] → `x-loose` 字段在 TS 中为 `unknown` 而非 `any`，强制调用方显式断言；覆盖率报告列出 `x-loose` 数，MVP 每实现一个方法就以 ADR 补类型。
- [CI 时长超过 20 分钟目标] → 矩阵并行 + `Swatinem/rust-cache` + pnpm store 缓存；`test-features` 中容器类组合（ClickHouse、Typesense）拆为独立 job 并行；超时作业记录到周报。
- [“目录不存在即通过”被滥用] → 豁免列表写死在 workflow 中且只覆盖 `crates/mp-server`、`sdk/core`、`web/apps/*` 三处，G2/G3 检查任务中逐项删除。
- [生成物合并冲突频繁] → 生成物每文件按方法 ID 排序、每方法一段，冲突时直接重新生成；PR 模板提示“只改 catalog，再跑生成器”。

## Migration Plan

1. 第 1 周：仓库骨架、规范文档、fmt/clippy/deny/secrets/测试运行器在空 workspace 上变绿；分支保护开启。
2. 第 1–2 周：解析器与 `catalog.json`；第 2–3 周：派生物、`--check`、覆盖率报告、`product-check`、破坏性变更检查（首个基线 = G1 时的 `catalog.json`）。
3. 第 3 周 G1：生成器可用，f2/f6/f8 开始消费生成物。
4. 回滚：生成器出错时可把 `catalog-drift` 临时设为报告模式（需 2 名 CODEOWNERS 批准的 PR），生成物保留上一版本，不影响已合并代码。

## Open Questions

- `catalog.md` 载荷中个别字段的精确类型（如 `bundle_ids`、`allowed_domains` 内部结构）由哪个 MVP 在何时以 ADR 补齐——不影响本 change 的生成规则与任务，只影响 `x-loose` 计数何时归零。
