# Spec Delta

## Purpose

规定代码合并到主干前必须通过的质量门禁：仓库与分支规则、编译矩阵、测试与覆盖率、依赖与密钥审计、前端与 SDK 构建，以及契约与产品校验，使六条泳道在同一标准下并行交付。

## ADDED Requirements

### Requirement: 主干只接受通过全部阻断检查的 PR
主干 `master` MUST 受保护，只接受 squash 方式合并的 PR；`ops/cicd-and-migrations.md` §3 中标为阻断的作业 SHALL 全部配置为必过检查，任一失败时 PR 不可合并。普通 PR 需 1 名审阅批准；改动 `db/migrations/`、`db/roles.sql`、`db/rls.sql`、`docs/contracts/`、`docs/detailed-design/security/` 的 PR MUST 需 2 名 CODEOWNERS 批准。

#### Scenario: 必过检查失败
- **WHEN** PR 的 `clippy` 作业失败
- **THEN** 合并按钮不可用，直接 push 到 `master` 被拒绝

#### Scenario: 迁移改动双人批准
- **WHEN** PR 新增 `db/migrations/0015_x/up.sql` 且只有 1 名 CODEOWNERS 批准
- **THEN** PR 不可合并，直到第 2 名 CODEOWNERS 批准

### Requirement: 分支命名与 CI 触发
分支名 MUST 匹配 `feature/<task-id>-<slug>`、`fix/<slug>` 或 `release/<x.y>`；CI SHALL 在 `master` 与 `feature/**` 的 push 以及所有 PR 上运行。提交信息 MUST 符合 Conventional Commits。

#### Scenario: 非法分支名
- **WHEN** 推送分支 `wip-login` 并发起 PR
- **THEN** `branch-name` 检查失败并提示合法格式

#### Scenario: 非规范提交信息
- **WHEN** PR 中某提交信息为 `update stuff`
- **THEN** `commitlint` 检查失败

### Requirement: 格式与静态检查阻断
`cargo fmt --all -- --check` 与 `cargo clippy --workspace --all-targets -- -D warnings` MUST 作为阻断作业在所有 PR 上运行；任一输出差异或警告 SHALL 使作业失败。

#### Scenario: 存在 clippy 警告
- **WHEN** PR 引入一个未使用变量
- **THEN** `clippy` 作业以非零码失败

#### Scenario: 格式不符
- **WHEN** PR 中某 `.rs` 文件未经 `rustfmt` 格式化
- **THEN** `fmt` 作业失败

### Requirement: 服务端 feature 编译矩阵
CI MUST 对 `mp-server` 运行以下编译组合且全部通过：默认 feature；`--no-default-features --features diesel-backend`；`--all-features --all-targets`；以及单独的 `im`、`scylla-backend`、`search-typesense`、`analytics-duckdb`、`analytics-clickhouse`。任一组合编译失败 SHALL 阻断合并。

#### Scenario: 门控遗漏
- **WHEN** PR 在非 `im` 代码中无条件引用了 IM 模块符号
- **THEN** `test-no-default` 作业编译失败

#### Scenario: 全特性编译
- **WHEN** PR 修改分析模块
- **THEN** `test-features` 作业对 `--all-features` 与 `analytics-duckdb`、`analytics-clickhouse` 分别编译通过才算成功

### Requirement: 测试使用抛弃型 PostgreSQL 17 且禁止静默跳过
L1 / L2 测试 MUST 在 CI 服务容器 PostgreSQL 17、Redis 7、MinIO 上运行，每个测试 SHALL 使用独立数据库或独立租户，随机端口、结束即销毁。测试运行器 MUST 在输出中出现 `Skipping` 时以退出码 86 失败；除 `#[ignore = "slow: …"]` 外的 `#[ignore]` SHALL 被检查拒绝。

#### Scenario: 测试因缺少数据库而跳过
- **WHEN** 某契约测试在未取得数据库连接时打印 `Skipping` 并返回
- **THEN** 严格运行脚本以退出码 86 结束，`test-default` 作业失败

#### Scenario: 无理由忽略测试
- **WHEN** PR 给失败的测试加上 `#[ignore]`
- **THEN** `ignore-check` 失败并输出该测试位置

#### Scenario: 测试库相互隔离
- **WHEN** 两个契约测试并行写入同名租户
- **THEN** 二者各自在独立数据库中成功，互不可见对方数据

### Requirement: 覆盖率门禁
Rust 改动行覆盖率（`cargo llvm-cov` 按 diff 计算）MUST ≥ 90%；返回错误码的分支 SHALL 100% 有测试；新增错误码 MUST 各有一个触发测试与三语言 i18n key 测试。前端 composables 与 store 的 vitest 行覆盖率 MUST ≥ 70%。低于门槛时作业失败并输出未覆盖行。

#### Scenario: 改动覆盖不足
- **WHEN** PR 新增 100 行 Rust 代码，测试只覆盖其中 80 行
- **THEN** `coverage` 作业失败并列出未覆盖的文件与行号

#### Scenario: 前端覆盖达标
- **WHEN** PR 修改 `useMutation`，其 vitest 行覆盖率为 75%
- **THEN** 前端覆盖率检查通过

### Requirement: 依赖与许可证审计
`cargo deny check` MUST 在所有 PR 上阻断运行：禁止依赖 `sqlx`、`sea-orm`、`openssl-sys`；许可证只允许白名单内的宽松许可证；依赖来源只允许 crates.io（例外须在 `deny.toml` 登记理由）。`cargo audit` SHALL 同时运行，存在未豁免的安全公告时失败。

#### Scenario: 引入被禁 crate
- **WHEN** PR 在任一 crate 依赖中引入 `openssl-sys`（直接或传递）
- **THEN** `deny` 作业失败并输出依赖路径

#### Scenario: GPL 许可证
- **WHEN** PR 引入许可证为 GPL-3.0 的 crate
- **THEN** `deny` 作业失败

#### Scenario: 分析后端依赖允许
- **WHEN** 启用 `analytics-duckdb`、`analytics-clickhouse` 引入 `duckdb`、`clickhouse` crate
- **THEN** `deny` 作业不因这两个 crate 失败

### Requirement: 密钥泄露扫描
gitleaks MUST 在所有 PR 上阻断运行，规则 SHALL 覆盖 `ids-time-config.md` §1 的全部不透明 token 前缀（`mpat_`、`mprt_`、`mpdv_`、`mpac_`、`mpcr_`、`hk_`、`mpmt_`、`mplt_`、`mps_`、`mphu_`、`whsec_`）与 JWT 形态；测试 fixture 中的假值 MUST 使用登记的允许清单。

#### Scenario: 提交真实形态 token
- **WHEN** PR 在源码中写入 `mps_` 加 43 位 base64url 字符串
- **THEN** `secrets` 作业失败并指出文件与行号

#### Scenario: 登记的测试哨兵
- **WHEN** fixture 中使用允许清单内以 `MP_SENTINEL_` 开头的串
- **THEN** `secrets` 作业通过

### Requirement: 前端构建与测试
改动 `web/**` 的 PR MUST 依次通过 `pnpm install --frozen-lockfile`、`pnpm typecheck`（vue-tsc）、`pnpm test:unit`（vitest），并对 `web/apps/*` 下每个应用执行 `pnpm -F @mp/<app> build`；任一步失败 SHALL 阻断。

#### Scenario: 锁文件不一致
- **WHEN** PR 修改 `package.json` 依赖但未更新 `pnpm-lock.yaml`
- **THEN** `frontend` 作业在安装步骤失败

#### Scenario: 某应用构建失败
- **WHEN** 租户应用存在类型错误
- **THEN** `frontend` 作业在 typecheck 步骤失败

### Requirement: SDK 四目标编译
改动 `sdk/**` 的 PR MUST 对 `mp-sdk-core` 在 `aarch64-linux-android` 与 `x86_64-linux-android`、`aarch64-apple-ios`、`wasm32-unknown-unknown`、`aarch64-unknown-linux-ohos` 四类目标编译通过；Harmony NAPI 壳编译检查在 Harmony 绑定合入前为报告模式，合入后 SHALL 转为阻断。

#### Scenario: wasm 目标编译失败
- **WHEN** PR 在 `mp-sdk-core` 默认 feature 中引入只支持原生线程的依赖
- **THEN** `sdk-wasm` 作业失败

#### Scenario: Harmony 绑定合入后阻断
- **WHEN** Harmony NAPI 壳已合入主干后，PR 使其 `ohpm` 编译失败
- **THEN** `sdk-harmony` 作业失败并阻断合并

### Requirement: 仓库卫生静态检查
CI MUST 阻断以下任一命中：`sdk/` 下源码出现 `block_on`；`crates/`、`sdk/`、`web/` 下出现 `uakweb`、`UakWeb`、`agent-base`、`Agent Base` 品牌词（允许清单除外）；迁移目录出现 `p2p_` 引用。

#### Scenario: SDK 中阻塞调用
- **WHEN** PR 在 `sdk/core/src` 中调用 `block_on`
- **THEN** `sdk-static` 作业失败并输出位置

#### Scenario: 残留上游品牌词
- **WHEN** PR 的日志前缀含 `uakweb`
- **THEN** `brand-check` 作业失败

### Requirement: 契约与产品校验作业
`catalog-drift`、`product-check`、`adr-check` 与 `dd`（DD 校验器与 Mermaid 渲染校验）MUST 作为阻断作业运行；`catalog-drift` 与 `adr-check` 在所有 PR 上运行，`product-check` 在改动 catalog、`permissions.json` 或 `web/**` 时运行，`dd` 在改动 `docs/**` 时运行。

#### Scenario: DD 中 Mermaid 图语法错误
- **WHEN** PR 修改 `sequences/core-flows.md` 导致某张图无法渲染
- **THEN** `dd` 作业失败

#### Scenario: 只改前端触发产品校验
- **WHEN** PR 只改动 `web/apps/developer/**`
- **THEN** `product-check` 作业运行，`dd` 作业不运行

### Requirement: PR 证据与缺陷登记
PR 描述 MUST 使用仓库模板，包含 RED 失败输出与 GREEN 全量输出证据段（AI-TDD）；标题以 `fix` 开头的 PR SHALL 同时修改 `BugFixIndex.md` 新增一条记录。缺少任一项时 `pr-check` 失败。

#### Scenario: 缺少 RED 证据
- **WHEN** feature PR 描述中 RED 证据段为空
- **THEN** `pr-check` 失败并提示补充失败输出

#### Scenario: 修复未登记
- **WHEN** 标题为 `fix: …` 的 PR 未改动 `BugFixIndex.md`
- **THEN** `pr-check` 失败
