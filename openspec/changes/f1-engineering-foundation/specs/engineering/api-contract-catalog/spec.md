# Spec Delta

## Purpose

把 `docs/detailed-design/api/catalog.md` 定为接口契约单源：生成机器可读的 `catalog.json` 及服务端、SDK、前端、权限、OpenAPI 全部派生物，并在 CI 中阻止派生物与单源漂移。

## ADDED Requirements

### Requirement: catalog.json 由 catalog.md 生成且双向一致
生成器 MUST 从 `docs/detailed-design/api/catalog.md` 生成 `docs/contracts/catalog.json`，每条记录含 `id`、`http{method,path}`、`surface`、`roles[]`、`idempotent`、`request_schema`、`response_schema`、`paginated`、`revisioned`。`catalog.json` 与 `catalog.md` 的方法 ID 集合 SHALL 完全相等，任一侧多出或缺少方法 ID 时校验 MUST 失败。

#### Scenario: 冻结的 catalog 生成 262 条
- **WHEN** 在 DD 冻结版本上运行 `node scripts/gen-sdk.mjs`
- **THEN** `catalog.json` 恰有 262 条方法记录，按前缀计数为 admin 82、tenant 68、dev 52、oauth 17、open 17、auth 12、dist 10、public 4

#### Scenario: 手改 catalog.json 新增方法
- **WHEN** 有人在 `catalog.json` 中加入 `catalog.md` 不存在的方法 ID 后运行 `gen-sdk.mjs --check`
- **THEN** 命令以非零码退出并输出该方法 ID 与“catalog.md 中不存在”

### Requirement: 方法 ID 展开规则唯一
生成器 MUST 把 catalog 表格首列中用顿号并列的多个方法 ID 展开为独立条目，并把 `{dev,tenant,admin}.<rest>` 形式展开为三个面各一条；HTTP 列中顿号并列的路径 SHALL 按出现顺序一一对应到方法 ID。展开后出现重复方法 ID、或方法 ID 数与路径数无法对应时，生成 MUST 失败。

#### Scenario: 站内信三面展开
- **WHEN** 解析 §8b 的 `{dev,tenant,admin}.inbox.list`
- **THEN** 产出 `dev.inbox.list`、`tenant.inbox.list`、`admin.inbox.list` 三条，路径分别挂在 `/api/v1/dev`、`/api/v1/tenant`、`/api/v1/admin` 下的 `GET /inbox`

#### Scenario: 合并行展开
- **WHEN** 解析行 `` `dev.orgs.list`、`dev.orgs.get` `` 与 HTTP `` `GET /orgs`、`/orgs/{org}` ``
- **THEN** 产出 `dev.orgs.list → GET /api/v1/dev/orgs` 与 `dev.orgs.get → GET /api/v1/dev/orgs/{org}` 两条

#### Scenario: 重复方法 ID
- **WHEN** catalog.md 中同一方法 ID 出现在两行
- **THEN** 生成失败并报告重复的方法 ID 与两处行号

### Requirement: 共用认证方法按面挂载
`auth.*` 方法 SHALL 在 catalog.json 中保持单一方法 ID，并以 `surfaces: ["dev","tenant","admin"]` 标注；派生的路由与 SDK 方法 MUST 在三个控制台面各生成一份，路径带各自前缀；仅限 dev 面的方法（`auth.register`）SHALL 只生成 dev 面一份。

#### Scenario: 登录在三面各一份
- **WHEN** 生成 `auth.login`
- **THEN** 产物含 `POST /api/v1/dev/auth/login`、`POST /api/v1/tenant/auth/login`、`POST /api/v1/admin/auth/login` 三个路由描述与三个命名空间下的 SDK 方法

#### Scenario: 注册仅开发者面
- **WHEN** 生成 `auth.register`
- **THEN** 只有 `POST /api/v1/dev/auth/register`，tenant 与 admin 命名空间不含该方法

### Requirement: 生成物只含内容哈希且可复现
生成器 MUST 计算 `contract_hash`（`catalog.json` 规范化内容、不含 `contract_hash` 字段本身的 sha256 前 8 位），写入 `catalog.json` 与所有产物头部。提交的生成物 MUST NOT 含 git sha。相同 catalog 重复生成 SHALL 得到逐字节相同的产物，与当前提交无关。

#### Scenario: 重复生成无差异
- **WHEN** 连续两次运行 `gen-sdk.mjs`，期间新增一个不改 catalog 的提交
- **THEN** 两次输出的全部文件 sha256 相同，`contract_hash` 匹配正则 `^[0-9a-f]{8}$`

#### Scenario: catalog 变化改变内容哈希
- **WHEN** catalog.md 某方法载荷新增一个可选字段后重新生成
- **THEN** `contract_hash` 改变

### Requirement: 构建时组合 contract_release_id
构建与发布流程 MUST 组合 `contract_release_id = <git HEAD sha 前 12 位>-<contract_hash>`，由服务端 `/api/v1/version` 与 SDK 握手报告；该值 SHALL NOT 写回任何提交的生成物。

#### Scenario: 构建输出发布 ID
- **WHEN** 在有提交的工作区运行 `node scripts/contract/release-id.mjs`
- **THEN** 输出匹配 `^[0-9a-f]{12}-[0-9a-f]{8}$`，后 8 位等于 `catalog.json` 的 `contract_hash`

#### Scenario: 无提交时报错
- **WHEN** 在尚无任何提交的仓库运行该命令
- **THEN** 以非零码退出并提示需要至少一个提交

### Requirement: 每个方法 ID 生成完整派生物
对 catalog.json 中每个有 HTTP 路由的方法 ID，生成器 MUST 恰好产出：一个服务端 handler trait 及其请求 / 响应 DTO、一个 `mp-sdk-core` management 方法（`admin.*` 归入 `ops` 命名空间）、一个 TS 函数与类型、一个权限码常量、一个 OpenAPI operation。HTTP 列为 `—` 的条目（`open.authorizations.webhook_events`）SHALL 只生成类型与权限码，并在覆盖率报告中标为 `no_route`。

#### Scenario: 派生物计数
- **WHEN** 生成完成后运行产物计数检查
- **THEN** 服务端 handler trait 数、TS 函数数、权限码数、OpenAPI operation 数均等于有路由的方法 ID 数（按面展开后），无多无少

#### Scenario: 无路由条目
- **WHEN** 生成 `open.authorizations.webhook_events`
- **THEN** 产出事件目录类型与权限码常量，不产出路由、handler trait 与 SDK 方法，覆盖率报告该条状态为 `no_route`

### Requirement: 派生物命名稳定
派生物命名 MUST 遵循 `sdk/console-sdk.md` §3：Rust DTO 为 `<Ns><Resource><Verb>Request` / `…Response`，字段 snake_case；TS 调用形如 `sdk.management.<ns>.<resource>.<verbCamel>(pathArgs…, body?, opts?)`，DTO 字段保持 snake_case；权限码常量值等于方法 ID。路径参数 SHALL 按出现顺序成为位置参数。

#### Scenario: 审核裁决命名
- **WHEN** 生成 `tenant.reviews.decide`（`POST /reviews/{id}:decide`）
- **THEN** Rust 产物含 `TenantReviewsDecideRequest`，TS 产物含 `sdk.management.tenant.reviews.decide(id, body)`，权限码 `PERM.tenant.reviews.decide === 'tenant.reviews.decide'`

#### Scenario: 运营面命名空间
- **WHEN** 生成 `admin.tenants.suspend`
- **THEN** SDK 方法位于 `ops` 命名空间，请求路径前缀为 `/api/v1/admin`

### Requirement: 未实现方法不挂载路由
服务端 MUST 只挂载已提供实现的方法 ID 路由；未实现方法的请求 SHALL 落到默认处理，返回 HTTP 404 与错误信封 `code=1002`（`ResourceNotFound`）。本 change 不得为“未实现”新增任何错误码。

#### Scenario: 调用未实现方法
- **WHEN** 服务端尚未实现 `dev.releases.create`，客户端发送合法认证的 `POST /api/v1/dev/apps/{app}/releases`
- **THEN** 响应 HTTP 404，body 为 `{"code":1002,"error_key":"error.resource.not_found",…,"request_id":…}`

#### Scenario: 错误码词典不变
- **WHEN** 对比本 change 合并前后的 `error-codes.md` 与 `locales/*.toml` 的码集合
- **THEN** 两者码集合相同

### Requirement: 实现覆盖率报告
生成器 MUST 输出覆盖率报告 `contracts/coverage.json` 与 Markdown 摘要，按面列出每个方法 ID 的状态 `implemented | unimplemented | no_route`；各状态计数之和 SHALL 等于 262。CI 每次运行 MUST 将报告作为产物上传。

#### Scenario: 基座初期报告
- **WHEN** 服务端尚无任何业务方法实现时运行覆盖率生成
- **THEN** 报告 `implemented=0`、`no_route=1`、`unimplemented=261`，合计 262

#### Scenario: 实现后计入
- **WHEN** 服务端挂载了 `auth.login` 的实现后重新运行
- **THEN** `auth.login` 状态变为 `implemented`，摘要中 implemented 计数加 1

### Requirement: 漂移检查阻断合并
`node scripts/gen-sdk.mjs --check` MUST 重新生成全部产物并与工作区已提交内容比较，任何差异 SHALL 使命令以非零码退出并列出差异文件。该检查作为 `catalog-drift` 作业在每个 PR 上运行。

#### Scenario: 手改生成文件
- **WHEN** 有人直接编辑生成的 TS 类型文件后提交 PR
- **THEN** `catalog-drift` 作业失败并列出该文件路径

#### Scenario: catalog 改了但未重新生成
- **WHEN** PR 修改了 catalog.md 的载荷但未提交重新生成的产物
- **THEN** `catalog-drift` 作业失败

### Requirement: 权限清单与 catalog 一致
`docs/product/permissions.json` 的 `methods` 键集合 MUST 等于 catalog 方法 ID 集合；每个方法 SHALL 至少有一个角色；dev / tenant 面角色 MUST 与 catalog 角色列按 `product/user-stories.md` 附录 A 规则 1 逐字对应；`admin.*` 条目 SHALL 由生成器从 catalog §5 角色列生成，不得手写。

#### Scenario: 权限清单缺方法
- **WHEN** catalog 新增 `tenant.foo.bar` 而 `permissions.json` 未添加
- **THEN** `product-check` 作业失败并报告缺失的方法 ID

#### Scenario: 方法无角色
- **WHEN** `permissions.json` 中某方法 `roles` 为空数组
- **THEN** `product-check` 作业失败

#### Scenario: 手改运营面条目
- **WHEN** 有人手改 `permissions.json` 中 `admin.tenants.suspend` 的角色
- **THEN** `catalog-drift` 作业失败，因为重新生成的 `admin.*` 条目与提交不一致

### Requirement: 禁止 catalog 之外的接口
服务端挂载的路由、SDK management 方法与前端 `v-auth` 权限码 MUST 全部属于 catalog 方法 ID 集合（健康、`/metrics`、`/api/v1/version` 除外）；出现集合外的项时检查 SHALL 失败。

#### Scenario: 手写额外路由
- **WHEN** 服务端注册了 catalog 中不存在的 `GET /api/v1/dev/debug`
- **THEN** 路由清单比对检查失败并输出该路径

#### Scenario: 前端使用未知权限码
- **WHEN** 前端模板含 `v-auth="'dev.apps.clone'"`
- **THEN** `product-check` 作业失败

### Requirement: 对上一发布的破坏性变更检查
CI MUST 将本次 `catalog.json` 与上一发布的 `catalog.json` 比较；删除字段、修改字段类型、删除枚举值、删除方法 SHALL 使检查失败，除非路径 major 升级；删除方法前该方法 MUST 已在 `permissions.json` 标 `deprecated` 满一个发布列车。

#### Scenario: 删除响应字段
- **WHEN** PR 从 `dev.apps.get` 的响应中删除一个字段
- **THEN** 破坏性变更检查失败并报告方法 ID 与字段名

#### Scenario: 新增可选字段
- **WHEN** PR 只为某请求新增可选字段
- **THEN** 破坏性变更检查通过

### Requirement: 契约变更只走 ADR
修改 `docs/detailed-design/api/catalog.md`、`_conventions/*`、`db/schema.md` 或 `docs/contracts/**` 的 PR MUST 在 `docs/adr/` 新增或引用一份状态为“已接受”的 ADR，且 SHALL 获得 2 名 CODEOWNERS 批准；缺少 ADR 引用时 `adr-check` 检查失败。

#### Scenario: 无 ADR 修改契约
- **WHEN** PR 修改 catalog.md 但 PR 描述与改动中都没有 `docs/adr/NNNN-*.md` 引用
- **THEN** `adr-check` 失败，PR 不可合并

#### Scenario: 附 ADR 修改契约
- **WHEN** PR 新增 `docs/adr/0003-*.md`（状态“已接受”）并在描述中引用，且有 2 名 CODEOWNERS 批准
- **THEN** `adr-check` 通过
