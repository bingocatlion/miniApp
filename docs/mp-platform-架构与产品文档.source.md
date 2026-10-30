---
template: doc
theme: blueprint
title: Owl 小程序 SaaS 开放平台 技术架构与产品文档
subtitle: 多租户 SaaS · 四个控制面 · dimina 基座 + 全能力 SDK · 平台级 OAuth 2.0 授权中心 · Rust 服务端与 SDK 内核（迁自 agent-code-platform）
version: v0.6 · 2026-10-29 · 设计冻结版：决策 D1–D18 冻结；与详细设计 docs/detailed-design 对齐（契约修订 R1–R25）；前端基座改 soybean-admin main v2.3
基座: dimina v1.8.0 · soybean-admin main v2.3.0 · agent-code-platform crates/backend
权威: 字段级细节以 docs/detailed-design 为准（_conventions > db > api/catalog > 其余）；本文件描述架构与产品范围
---
目标：平台方以 SaaS 形式向企业租户出售小程序生态能力。租户在自己的管理平台里管理宿主 App、开发者与小程序审核；开发者用 dimina 基座 SDK 开发小程序并在开发者平台登记、传包、提审、上架、灰度、下架；平台运营后台管理租户、套餐、全局合规与系统。服务端整体搬用 agent-code-platform 已实现的 Rust 基座、协议、搜索、i18n、分析与可插拔存储。

客户端完整复用其 Rust SDK 内核。身份授权、文件、媒体、离线存储、P2P、动画贴纸、IM 都经 dimina `extBridge` 开放给小程序。平台同时是租户内所有小程序的 OAuth 2.0 授权服务器。开发者只需登记自己的服务器，就得到登录、授权、撤权与开放 API。

## A 结论

```callout ok 架构结论（v0.4）
1. 形态：SaaS 多租户。平台运营方 → 租户（企业客户）→ 租户的宿主 App 与开发者组织 → 小程序。四个面：官网、开发者平台、租户管理平台、平台运营后台。
2. 服务端：一个 Rust 模块化单体 `mp-server`，整体复制 agent-code-platform 的 `crates/backend`。保留认证、租户隔离、RBAC、菜单、文件、审计、监控、i18n、搜索适配器、分析 trait、缓存、存储、MQ 抽象；IM 消息域与协议服务保留为 cargo feature `im`，默认关闭。
3. 可插拔后端：PostgreSQL 17 唯一权威库；可选 ScyllaDB、Redis、S3（本地 / 代理 / 直连）、NATS、Typesense / Meilisearch、DuckDB / ClickHouse、Quickwit，全部按 agent-base 的 cargo feature + 运行期 `*_BACKEND` 环境变量选择。
4. 统计分析：事件经持久 outbox 写入 `AnalyticsWriter`；单实例默认 DuckDB，集群用 ClickHouse；两者实现同一组 trait，查询经 `AnalyticsReader` 给三个控制台看板。
5. 审核：两级可配。租户审核是默认必经环节，平台复核按租户套餐开关。
6. 协议与基座 SDK 对接不变：`{code,message,data}` 信封、数字错误码、dimina 原生 `updateManifestUrl` 清单协议，不改 dimina 源码。
7. 全能力 SDK：fork `crates/uakweb-sdk-core` 全部模块为 `mp-sdk-core`。核心含 auth / file / store / media / request / updates；`im`、`im-group`、`p2p`、`animation`（含贴纸）、`e2ee`、`ffmpeg-linked` 为可选 feature，全部迁入并开放给小程序。经 UniFFI / wasm / NAPI 绑定注册为 dimina ext 模块，小程序用 `@mp/miniapp-sdk` 调用。
8. 授权中心：平台为每个租户充当 OAuth 2.0 / OIDC 授权服务器。小程序是机密客户端：公开部分在 SDK 做 PKCE，机密部分在开发者服务器。用户在 SDK UI 内登录与同意，可随时管理已授权小程序。开发者在开发者平台登记服务器域名、凭据、scope 与 Webhook。开发者服务器经 token 调用平台开放 API，不再自建登录授权。
9. 双能力面：SDK 照搬 agent-base 的 realtime（WSS）+ management（HTTP）两面设计。三个控制台都通过 `@mp/console-sdk`（wasm 内核 + TS 壳）接入 management 面，业务逻辑集中在 SDK；运营后台可 combined 接入 realtime 做实时审核；宿主 App 构建永不编译 management 面。
```

```callout info v0.6 变更（设计冻结）
设计已冻结（2026-10-30），与详细设计 `docs/detailed-design` 对齐：

- 前端基座改 soybean main v2.3；D1–D18 冻结。
- dimina 已按源码核实：清单令牌 `mpmt_`、启动前检查 `launch:check`、启动票据 `mplt_`。
- `launch:check` 是 SDK 能力集、域名白名单、规范 appId 的唯一来源。
- SDK 用公开 PKCE 子客户端 `<app_id>.sdk` 取用户 token；设备会话 `mpdv_`。
- Host Key 增 HMAC 派生密钥；ClickHouse 按月分区、端口 29009；组织索引 `orgs_`。
- 完整修订 R1–R49 见 `docs/detailed-design/01-review-and-readiness.md` §6。
```

```kv cols=3
* 品牌: Owl（ADR-0008）；技术工作名 mp-platform（crate 前缀 `mp-`，对应 agent-code-platform 的 `ab-`）
服务端: Rust 1.96 · actix-web 4 · diesel 2.3.5 · PostgreSQL 17 · Redis 7 · S3/MinIO
可选后端: ScyllaDB 5.4 · NATS · Typesense / Meilisearch · DuckDB / ClickHouse · Quickwit
前端: soybean-admin main v2.3.0 · Vue 3.5 · NaiveUI 2.45 · elegant-router · @sa/axios · UnoCSS · Pinia · vue-router 5 · vue-i18n 11 · pnpm monorepo
基座: dimina 1.8.0 · DMCC 编译器 @dimina/compiler 1.2.2 · JSSDK 1.0.72
SDK 内核: uakweb-sdk-core（Rust，约 15 万行）· UniFFI 0.28 Kotlin / Swift · wasm-bindgen TS · Dart C ABI
端: Android API 26+ · iOS 14+ · HarmonyOS 5 · Web
```

## B 三个基座的现状与复用边界

| 基座 | 版本与形态 | 直接复用 | 不复用 / 需改造 |
|---|---|---|---|
| dimina | v1.8.0，Apache-2.0。DMCC 编译器、逻辑层（QuickJS / JSC / Worker）、渲染层（Vue）、三端原生容器 | ok 编译产物格式、`updateManifestUrl` 远程清单、`installMiniProgram` 宿主托管、`extBridge` 扩展、`versionCode` 覆盖规则 | warn 无 `wx.login` 原生实现、无 openid、无应用列表 / 搜索 API、无签名 / 灰度 / 回滚（文档明确留给平台） |
| soybean-admin | main 分支 v2.3.0（2.x 最后维护大版本，稳定）。Vue 3.5 + NaiveUI 2.45 + elegant-router + `@sa/axios`，pnpm monorepo `packages/*`，`VITE_*` 环境变量 | ok 布局、主题、i18n、`hasAuth` 按钮权限、static / dynamic 路由模式、monorepo 共享包、`{code,msg,data}` 请求层 | warn 后端约定为 `/auth/getUserInfo`、`/route/getUserRoutes` 与成功码 `'0000'`；由 `@mp/console-sdk` 适配层转换，不改后端 |
| agent-code-platform | 设计稿 + 已迁入的 UakWeb Rust 代码。`crates/backend` 110 个集成测试 | ok `errors/`、`middleware/`、`services/{auth,user,tenant,menu,casbin_adapter,file}`、`repository/diesel_impl`、`i18n/` + `locales/`、`search/`、`analytics/{traits,models}`、`cache/`、`storage/`、`mq/`、`audit/`、`cluster/`、`monitoring/`、`db/{roles,rls}.sql`、`crates/infra/*`、`tools/ab-migrate`、`deploy/` | warn `messaging/`、`im-protocol`、`ab_im` 表改为 feature `im` 可选保留；no p2p、assistant、contacts、feed；`analytics/{duckdb_impl,clickhouse_impl}.rs` 已在其 S2 迁移中删除，需从 UakWeb 原仓库取回或按 trait 重写 |
| agent-code-platform SDK | `crates/uakweb-sdk-core` 约 15 万行 Rust；`sdk/bindings-ffi`（UniFFI → Kotlin / Swift，Dart C ABI）、`sdk/bindings-wasm`、`sdk/platforms/{android,ios,flutter,desktop}` | ok `auth`、`file_manager` / `file_transfer`（分片、续传、进度、缓存）、`app_kv`、`storage/`、`storage_manager/`、`messaging_client`、`sync_manager`、`transport/`、`updates/`、绑定与平台壳 | no `p2p/`、`animation/`、贴纸、E2EE；warn 无 Harmony ArkTS 绑定，需 C ABI → NAPI 自研 |

```callout warn 三个事实要先确认
soybean-admin 采用 main 分支 v2.3.0（D1 已冻结）；v3 是 ubean + Vean 的 beta 重写，不采用。agent-code-platform 的 `crates/backend` 当前 feature 只剩 `scylla-backend`、`redis-cache`、`s3-storage`、`mq-nats`、`search-typesense`、`search-meilisearch`、`otel`；`analytics-duckdb` 与 `analytics-clickhouse` 在 S2 被删，只留 `AnalyticsWriter / AnalyticsReader` trait 与 `AnalyticsBackend{DuckDB, ClickHouse, None}` 枚举。证据快照 `docs/agent-base/evidence/uakweb-snapshot-2026-10-27/backend.json` 记录了原文件 `backend/src/analytics/{duckdb_impl,clickhouse_impl}.rs` 与 `deploy/init/init_{duckdb,clickhouse}.sql`，需从 UakWeb 原仓库取回。
```

## C 产品定位：小程序 SaaS

**定位**：平台方运营一套多租户 SaaS。每个租户是一家企业客户，拥有自己的宿主 App、开发者生态与审核规则。租户之间数据、开发者、小程序、搜索索引与统计完全隔离。

**三方关系**：

```flow LR
*[平台运营方] -> [租户 A（企业客户）]: 开通、套餐、配额、合规复核
[平台运营方] -> [租户 B]
[租户 A（企业客户）] -> [宿主 App a1 / a2]: 签发 Host Key
[租户 A（企业客户）] -> [开发者组织 org1 / org2]: 邀请、审核、封禁
[开发者组织 org1 / org2] -> [小程序]: 登记、传包、提审、发布
[小程序] --> [宿主 App a1 / a2]: 上架后经清单分发
[终端用户] -> [宿主 App a1 / a2]: 打开小程序
```

| 用户面 | 用户 | 核心任务 | 域名建议 |
|---|---|---|---|
| 官网 | 匿名访客、潜在租户、开发者 | 产品介绍、文档、租户申请、开发者注册 | `www.example.com` |
| 开发者平台 | 开发者组织成员 | 小程序、版本、提审、发布、凭证、用量 | `developer.example.com` |
| 租户管理平台 | 租户管理员、租户审核员 | 宿主 App、开发者组织、小程序审核、上下架、租户看板、租户内搜索 | `console.example.com`（支持租户自定义域名） |
| 平台运营后台 | 平台运营、平台审核、财务、安全、审计 | 租户、套餐、配额、全局合规复核、系统与后端健康 | `ops.example.com`，企业网入口 |
| 宿主 App（dimina SDK） | 终端用户 | 清单拉取、包下载、小程序搜索、身份桥接、事件上报 | `dist.example.com` + CDN |
| 开发者后端 | 开发者服务器 | code2session、openid 查询 | `api.example.com` |

**做**：

- 租户开通、套餐与配额、租户品牌与自定义域名
- 小程序登记、包上传与校验、版本管理、i18n 元数据
- 两级审核（租户审核 + 平台复核可选）、上架下架、灰度与回滚
- 分发清单、小程序搜索、宿主身份桥接（code2session）
- 身份与授权中心：用户登录、OAuth 2.0 / OIDC 授权、同意管理、撤权、开发者服务器对接与 Webhook
- 全能力 SDK：文件上传下载、媒体压缩 / 转码（FFmpeg 可选）、离线存储、受信请求、IM（可选）
- 统计分析（DAU / MAU / 启动 / 更新 / 版本分布）、审计、通知

**不做（v1）**：IDE、云开发、支付、广告、租户间小程序互通、完整社交 IM（群组、媒体消息、已读撤回归企业版后续）。

## D 套餐与配额

| 维度 | 基础版 | 标准版 | 企业版 | 存储位置 |
|---|---|---|---|---|
| 宿主 App 数 | 1 | 5 | 不限 | `tenant_plan.max_host_apps` |
| 开发者组织数 / 席位 | 5 / 20 | 50 / 200 | 不限 | `max_orgs` / `max_seats` |
| 小程序数 | 20 | 200 | 不限 | `max_miniapps` |
| 单包 / 总包上限 | 4 MB / 20 MB | 8 MB / 40 MB | 可配 | `max_main_pkg_mb` / `max_total_pkg_mb` |
| 对象存储配额 | 10 GB | 100 GB | 可配 | `storage_quota_gb` |
| 审核模式 | 平台审核 | 租户审核 + 平台抽审 | 租户审核 | `review_mode` |
| 搜索 | 租户内关键词 | + 多语言 | + 向量 / 混合 | `search_tier` |
| 统计分析 | 7 天看板 | 90 天 | 自定义 + 导出 | `analytics_retention_days` |
| 自定义域名 / 品牌 | no | ok | ok | `custom_domain` / `branding` |
| i18n 语言数 | 1 | 3 | 不限 | `max_locales` |
| 文件能力配额（每小程序） | 1 GB / 50 MB 单文件 | 10 GB / 200 MB | 可配 | `file_quota_gb` / `max_file_mb` |
| IM 等级 | no | 客服 / 通知会话 | + 群组、媒体消息 | `im_tier` |
| 消息配额（每月） | — | 100 万条 | 可配 | `max_messages_month` |
| 授权中心 | openid / profile | + phone / email / unionid、Webhook | + `private_key_jwt`、自定义 issuer 域名 | `auth_tier` |
| 媒体任务（每月） | 1 万 | 50 万 | 可配 | `max_media_jobs_month` |

套餐数值为默认建议，运营后台可改。配额检查在服务层统一做，超限返回 `TenantQuotaExceeded`（1304）。计费不在 v1；backend 的 `billing` 域保留在 git 历史，商业化时回搬。

## E 角色与权限矩阵

角色命名照搬 agent-code-platform `PRD-01` 的规范名，新增租户面角色。

| 角色 id | 所在面 | 画像 | 关键边界 |
|---|---|---|---|
| DeveloperAccount | 开发者 | 已注册、未加入组织 | 只能创建组织或接受邀请 |
| DeveloperOwner | 开发者 | 组织所有者，每组织 1 人 | 转让所有权、删除组织 |
| DeveloperAdmin | 开发者 | 技术负责人 | 成员、AppSecret、发布、下架 |
| DeveloperEditor | 开发者 | 工程师 | 建小程序、传包、提审 |
| DeveloperViewer | 开发者 | 产品 / 测试 | 只读 |
| EndUser | SDK / 账户 H5 | 终端用户，宿主映射或平台原生账号 | 只管本人资料与本人授权；不可自报 tenant / app |
| TenantOwner | 租户 | 企业客户负责人，每租户 1 人 | 套餐变更、租户管理员任免、删除租户申请 |
| TenantAdmin | 租户 | 租户运营 | 宿主 App、开发者组织、上下架、看板、租户设置 |
| TenantReviewer | 租户 | 租户审核员 | 审核本租户版本；不能审本人提交 |
| TenantHostAdmin | 租户 | 某宿主 App 接入负责人 | 只管本 App 的 Host Key 与上架白名单 |
| TenantAuditor | 租户 | 租户内审 | 只读，导出本租户审计 |
| PlatformAdmin | 运营 | 平台运营 | 全租户；高危动作需第二审批 |
| PlatformReviewer | 运营 | 平台复核员 | 合规复核与抽审 |
| PlatformFinance | 运营 | 财务 | 套餐、配额、后期计费 |
| PlatformSecurity | 运营 | 风控 | 强制下架、封禁租户 / 开发者、保全 |
| PlatformAuditor | 运营 | 审计 | 只读，导出全平台审计 |
| PlatformOps | 运营 | 平台运维 | 后端健康、索引重建、分析库切换 |

| 资源 × 动作 | DevOwner | DevAdmin | DevEditor | TenantAdmin | TenantReviewer | PlatformAdmin | PlatformReviewer | PlatformSecurity |
|---|---|---|---|---|---|---|---|---|
| 创建 / 删除小程序 | ok | ok | ok 创建 | no | no | no | no | no |
| 上传版本、提交审核 | ok | ok | ok | no | no | no | no | no |
| 租户审核通过 / 驳回 | no | no | no | ok | ok 非本人提交 | no | no | no |
| 平台复核通过 / 驳回 | no | no | no | no | no | ok | ok | no |
| 发布 / 灰度 / 回滚 | ok | ok | no | no | no | no | no | no |
| 开发者主动下架 | ok | ok | no | no | no | no | no | no |
| 租户强制下架 / 恢复 | no | no | no | ok | no | no | no | no |
| 平台强制下架（跨租户） | no | no | no | no | no | ok 第二审批 | no | ok |
| 邀请 / 封禁开发者组织 | no | no | no | ok | no | ok | no | ok |
| 登记宿主 App、签发 Host Key | no | no | no | ok | no | ok | no | no |
| 创建租户、改套餐 | no | no | no | no | no | ok | no | no |
| 封禁租户 | no | no | no | no | no | ok 第二审批 | no | ok |
| 查看本租户看板 / 搜索 | ok 本组织 | ok 本组织 | ok 本组织 | ok | ok | ok 全部 | ok 全部 | ok 全部 |
| 导出审计 | no | no | no | ok 本租户 | no | ok | no | ok |

机器可读矩阵放在 `docs/product/permissions.json`。Casbin 策略与前端 `v-auth` 按钮码都从它生成，照搬 agent-code-platform 的 `scripts/dd/product-check.mjs` 校验覆盖率。

## F 多租户模型与隔离

```flow TB
*[(平台 system tenant 0000…)] -> [租户 A]: PlatformAdmin 创建
[(平台 system tenant 0000…)] -> [租户 B]
[租户 A] -> [宿主 App a1]: TenantHostAdmin
[租户 A] -> [开发者组织 org1]: Owner/Admin/Editor/Viewer
[租户 A] -> [开发者组织 org2]
[开发者组织 org1] -> [小程序 appId1] -> [版本 v3 已上线]
[小程序 appId1] -> [版本 v4 租户审核中]
[版本 v3 已上线] --> [宿主 App a1]: 上架到宿主，清单可见
[租户 A] -> [(搜索索引 miniapps_tenantA)]
[租户 A] -> [(分析分区 tenant_id = A)]
group 租户 A 数据边界: 宿主 App a1, 开发者组织 org1, 开发者组织 org2, 小程序 appId1, 版本 v3 已上线, 版本 v4 租户审核中, 搜索索引 miniapps_tenantA, 分析分区 tenant_id = A
```

| 层 | 机制 | 来源 |
|---|---|---|
| 请求层 | `TenantIsolationMiddleware` 注入 `TenantContext{tenant_id, tenant_domain, tenant_status, is_system_admin}`；租户非 `active` 直接拒绝 | `crates/backend/src/middleware/tenant.rs` |
| 事务层 | `TenantTx::run(conn, tenant_id, f)` 第一条语句 `SELECT set_config('ab.tenant_id', $1, true)` | `repository/diesel_impl/tenant_tx.rs` |
| 数据库层 | RLS 策略 `p_tenant_isolation`，未设置租户时拒绝；每域 `mp_<d>_app` 单写角色 | `db/rls.sql`、`db/roles.sql` |
| 权限层 | Casbin `r = sub, dom, obj, act`，domain = 租户；`"*"` 域为平台超管 | `crates/backend/casbin/model.conf` |
| 搜索层 | 每租户一个索引 `miniapps_{tenant_id}`；查询强制附加 `tenant_id` 过滤，`filter_safety` 拒绝用户拼接过滤表达式 | `src/search/filter_safety.rs` |
| 分析层 | 事件必带 `tenant_id`；ClickHouse 按 `tenant_id` 分区；DuckDB 表以 `tenant_id` 为第一键 | `src/analytics/models.rs` |
| 对象存储 | `packages/{tenant_id}/{app_id}/{version_id}.zip`；下载用签名 URL | 新增 |
| 缓存 | Redis key 前缀 `mp:{tenant_id}:` | `src/cache` |

系统租户 `00000000-0000-0000-0000-000000000000` 保留为平台运营租户，这是后端已有常量 `SYSTEM_ADMIN_TENANT_ID`。租户管理员是在本租户域内授予 `tenant_admin` 角色的用户，不是新机制；租户管理平台与运营后台是两个前端应用，共用同一后端。

## G 小程序生命周期与两级审核

```flow LR
(登记小程序) -> [draft 草稿]
[draft 草稿] -> [uploaded 已上传]: 上传包
[uploaded 已上传] -> {校验?}
{校验?} -> [dev 开发版]: 通过
{校验?} -> [invalid 校验失败]
[dev 开发版] -> [tenant_review 租户审核中]: 提交审核
[tenant_review 租户审核中] -> {租户审核?}
{租户审核?} -> [rejected 已驳回]: 驳回
{租户审核?} -> {需平台复核?}: 通过
{需平台复核?} -> [platform_review 平台复核中]: review_mode 要求
{需平台复核?} -> *[approved 已通过]: 否
[platform_review 平台复核中] -> [approved 已通过]: 通过
[platform_review 平台复核中] -> [rejected 已驳回]: 驳回
[rejected 已驳回] --> [dev 开发版]: 修改后新版本
[approved 已通过] -> [gray 灰度中]: 发布 ratio<100
[approved 已通过] -> [online 线上]: 发布 ratio=100
[gray 灰度中] -> [online 线上]: 全量
[gray 灰度中] -> [rolled_back 已回滚]
[online 线上] -> [rolled_back 已回滚]
[online 线上] -> [superseded 被替代]: 新版本全量
[online 线上] -> [offline 已下架]: 开发者 / 租户 / 平台
```

| `tenant_plan.review_mode` | 流程 | 适用 |
|---|---|---|
| `platform_only` | 开发者提交 → 平台审核员 | 基础版、租户无审核团队 |
| `tenant_then_platform` | 租户审核 → 平台复核（全量或按比例抽审 `platform_sample_ratio`） | 标准版默认 |
| `tenant_only` | 租户审核 → 直接通过 | 企业版，平台保留事后强制下架权 |

| 对象 | 状态 | 谁改 |
|---|---|---|
| 租户 `tenant.state` | pending → active → suspended → tombstoned | PlatformAdmin；Security 封禁 |
| 小程序 `miniapp.state` | draft → active → suspended → tombstoned | 开发者创建；租户 / 平台封禁 |
| 小程序 `miniapp.listing` | unlisted → listed → delisted（开发者）/ tenant_offline（租户）/ platform_offline（平台） | 首次全量发布自动 listed |
| 版本 `miniapp_version.state` | 上图 | 开发者、租户审核员、平台复核员、发布网关 |
| 发布 `release` | stable / candidate 两槽，每槽指向一个版本与 `version_code` | 发布网关 |

每次发布、回滚都铸造新的、单调递增的 `version_code`，因为 dimina 只在清单 `versionCode` 更高时才下载覆盖。回滚用旧包内容发一个新号。

## H 核心流程：上传、审核、发布、分发

```sequence num
participants: 开发者, mp-server, 对象存储, 租户审核员, 平台复核员, 宿主App(dimina)
开发者 -> mp-server: POST /api/v1/dev/apps/{appId}/versions (multipart zip)
mp-server -> mp-server: 校验 main/app-config.json、main/logic.js、大小、appId、套餐配额
mp-server -> 对象存储: 存包，计算 sha256
mp-server --> 开发者: version_id，状态 dev
开发者 -> mp-server: POST versions/{id}:submit-review
mp-server --> 租户审核员: 租户待审队列（通知 outbox）
租户审核员 -> mp-server: POST /api/v1/tenant/reviews/{id}:decide approve
mp-server -> mp-server: review_mode=tenant_then_platform → 进入平台复核
mp-server --> 平台复核员: 平台待复核队列
平台复核员 -> mp-server: POST /api/v1/admin/reviews/{id}:decide approve
开发者 -> mp-server: POST releases:create ratio=10
mp-server -> mp-server: 铸造 version_code，写 candidate 槽，写搜索索引，写分析事件
== 分发 ==
宿主App(dimina) -> mp-server: POST /v1/dist/launch:check（Host 签名）→ allowed + 启动票据 mplt_
宿主App(dimina) -> mp-server: GET /v1/dist/apps/{appId}/manifest?mt=mpmt_…（dimina 原样请求）
mp-server -> mp-server: hash(device) % 100 < ratio ? candidate : stable
mp-server --> 宿主App(dimina): {code:0,data:{appId,path,versionCode,packageUrl,sha256}}
宿主App(dimina) -> 对象存储: 下载 packageUrl（CDN 签名 URL）
宿主App(dimina) -> mp-server: POST /v1/dist/events（update_ready / launch）
```

dimina 的清单解析已经接受外层 `data` 包裹，所以分发面直接用后端统一 `SuccessResponse` 信封返回。

```kotlin src=dimina/android/dimina/src/main/kotlin/com/didi/dimina/core/RemoteUpdateManager.kt lines=469-497
```

## I 开发者平台功能清单

| 模块 | 功能 | 后端接口（`/api/v1/dev`） | 复用来源 |
|---|---|---|---|
| 账号 | 注册、邮箱验证、登录、刷新、改密、MFA、语言偏好 | `/auth/{login,register,refresh,logout}` 已有 | backend `api/auth.rs` + `services/auth.rs` |
| 组织 | 创建组织、申请加入租户、邀请成员、角色、转让所有权 | `/orgs`、`/orgs/{id}/members`、`/orgs/{id}/invites` | 新增，DDL 参考 `0001_core` developer_org / developer_member |
| 小程序 | 登记（名称、图标、简介、类目、多语言名称）、生成 appId、申请上架到宿主 App | `/apps`、`/apps/{appId}`、`/apps/{appId}/i18n` | 新增 |
| 版本 | 上传包、校验报告、页面列表、分包体积、下载 | `/apps/{appId}/versions`、`/versions/{id}` | 文件上传复用 `services/file.rs` |
| 审核 | 提交、撤回、查看驳回原因（租户 / 平台两级）、补充材料 | `/versions/{id}:submit-review`、`:withdraw` | 新增 |
| 发布 | 发布、灰度比例、全量、回滚、发布记录 | `/apps/{appId}/releases`、`:rollout`、`:rollback` | 新增 |
| 上下架 | 开发者下架、重新上架、查看租户 / 平台下架原因 | `/apps/{appId}:delist`、`:relist` | 新增 |
| 服务器对接 | OAuth 客户端（`client_secret` / `private_key_jwt`）、服务器域名白名单、申请 scope、Webhook、IP 白名单、沙箱 / 生产 | `/apps/{appId}/oauth-client`、`/domains`、`/scopes`、`/webhooks` | `0018_console_sign_in`、`0017_developer_webhook_*`、`0020_bot_ip_allowlist`、`app_environment` |
| 授权与用户 | 已授权用户数、scope 分布、撤权记录；按 openid 查询授权状态 | `/apps/{appId}/authorizations` | 新增 |
| 用量 | 启动、DAU / MAU、更新成功率、版本分布、按宿主 App 拆分 | `/apps/{appId}/analytics/*` | `AnalyticsReader` |
| 搜索 | 本组织小程序与版本检索 | `/search?q=` | `SearchEngineAdapter` |

## J 租户管理平台功能清单

| 模块 | 功能 | 后端接口（`/api/v1/tenant`） | 复用来源 |
|---|---|---|---|
| 总览 | 租户看板：小程序数、待审数、DAU / MAU、更新成功率、配额用量 | `/dashboard` | `AnalyticsReader` + 配额表 |
| 宿主 App | 登记宿主 App（平台、包名 / BundleId）、签发 / 轮换 Host Key、上架白名单 | `/host-apps`、`/host-apps/{id}:rotate-key` | 新增 |
| 开发者 | 组织列表、入驻审批、成员、封禁 / 解封、实名资料 | `/developer-orgs`、`/developer-orgs/{id}:approve` | 新增 + `api/user.rs` |
| 小程序 | 本租户全部小程序、详情、类目、强制下架 / 恢复、推荐位 | `/apps`、`/apps/{appId}:force-offline` | 新增 |
| 审核 | 租户待审队列、领取、通过 / 驳回、审核模板、自审拦截 | `/reviews`、`/reviews/{id}:decide` | 新增 |
| 搜索 | 租户内小程序 / 开发者 / 版本全文检索，多语言 | `/search?q=&type=` | `SearchEngineAdapter` |
| 统计 | 租户维度 DAU / MAU / 启动 / 更新 / 留存，按宿主 App、小程序下钻，导出 CSV | `/analytics/*` | `AnalyticsReader` |
| 设置 | 审核模式（套餐允许范围内）、默认语言与启用语言、品牌 Logo、自定义域名、通知渠道 | `/settings` | 新增 |
| 成员 | 租户管理员 / 审核员 / 审计员任免 | `/members` | Casbin 域内角色 |
| 用户与授权 | 本租户终端用户（宿主映射 / 原生）、封禁、授权策略（禁用某些 scope、强制 MFA）、issuer 域名 | `/users`、`/auth-policy` | 新增 |
| 审计 | 本租户全部写操作、导出 | `/audit` | backend `audit/` |

租户管理平台只看本租户；所有查询在 `TenantContext` 下执行，Casbin 域固定为本租户，不提供租户切换。

## K 平台运营后台功能清单

| 模块 | 功能 | 后端接口（`/api/v1/admin`） | 复用来源 |
|---|---|---|---|
| 租户 | 开通、套餐、配额、停用、封禁（双人审批）、自定义域名审核、租户所有者任命 | `/tenants`、`/tenants/{id}/plan`、`:suspend` | backend `api/tenant.rs` + 新增 plan |
| 套餐 | 套餐模板增删改、配额项 | `/plans` | 新增 |
| 复核 | 平台待复核队列、抽审比例、合规驳回 | `/reviews`、`/reviews/{id}:decide` | 新增 |
| 跨租户管理 | 全平台小程序 / 开发者检索、强制下架、封禁开发者（跨租户） | `/apps`、`/developer-orgs` | 新增 |
| 搜索运维 | 索引列表、重建、健康；切换 Typesense / Meilisearch | `/search/indexes`、`:rebuild` | `SearchEngineAdapter` 索引管理方法 |
| 分析运维 | 分析后端健康、积压、补数、保留期；DuckDB → ClickHouse 迁移任务 | `/analytics/backend`、`:backfill` | `AnalyticsManager` |
| 全局看板 | 全平台与各租户的 DAU / MAU / 启动 / 更新趋势 | `/analytics/*` | `AnalyticsReader` |
| 权限 | 角色、策略、菜单同步 | `/policies`、`/roles`、`/menu/sync-policies` 已有 | backend `api/casbin.rs`、`api/menu` |
| i18n | 后端消息词条、前端词条、租户可覆盖词条 | `/i18n/messages` | backend `i18n/` |
| 授权中心运维 | scope 目录、签名密钥轮换（KMS）、issuer 列表、异常授权风控 | `/oauth/scopes`、`/oauth/keys:rotate` | 新增，ADR-0004 |
| 审计 | 全平台审计、导出 | `/audit` | backend `audit/` |
| 系统 | 健康、指标、配置、通知模板、后端选择只读视图 | `/health/{live,ready}`、`/metrics` 已有 | backend `monitoring/` |

PlatformAdmin 顶栏有租户切换器，切换只改请求头 `X-Tenant-Id`，服务端按 `can_access_tenant()` 校验。

## L 官网

| 页面 | 内容 | 实现 |
|---|---|---|
| 首页 | SaaS 价值主张、三端截图、租户开通三步、开发者接入三步 | soybean `blank` 布局公开路由 `requiresAuth:false` |
| 租户申请 | 企业信息、联系人、意向套餐；提交后进入运营后台待开通 | `POST /api/v1/public/tenant-applications` |
| 文档中心 | 宿主接入、小程序开发（指向 dimina 文档）、CLI、API、审核规范，多语言 | Markdown 静态构建 |
| 案例 / 公告 | 租户展示、版本公告 | `/api/v1/public/*` 匿名读 |
| 注册 / 登录 | 跳转开发者平台或租户管理平台 | 链接 |

## M 系统总体架构

```flow TB
[官网] -> [网关 / WAF]: HTTPS
[开发者平台 Vue] -> [网关 / WAF]
[租户管理平台 Vue] -> [网关 / WAF]: 租户自定义域名
[平台运营后台 Vue] -> [企业网入口]
[宿主 App + dimina + mp-host-sdk] -> [网关 / WAF]: 清单 / 搜索 / 事件
[开发者业务后端] -> [网关 / WAF]: /oauth2/token · /v1/open/*
[账户 H5 我的授权] -> [网关 / WAF]
[网关 / WAF] -> *[mp-server 集群 N 实例]
[企业网入口] -> [mp-server 集群 N 实例]: ops 角色
[mp-server 集群 N 实例] -> [(PostgreSQL 17 唯一真相源)]
[mp-server 集群 N 实例] -> [(Redis 7 缓存 / 限流 / 集群注册)]
[mp-server 集群 N 实例] -> [(S3 / MinIO 包存储)]
[(S3 / MinIO 包存储)] -> [CDN]: 签名 URL
[宿主 App + dimina + mp-host-sdk] --> [CDN]: 下载 zip
[mp-server 集群 N 实例] -> [(Typesense / Meilisearch)]: 索引 worker
[mp-server 集群 N 实例] -> [(DuckDB 本地 / ClickHouse 集群)]: 分析 outbox worker
[mp-server 集群 N 实例] --> [NATS 可选]: 节点总线
[mp-server 集群 N 实例] --> [邮件 / Webhook]: 通知 outbox worker
[mp-server 集群 N 实例] --> [OTel Collector → Prometheus / Tempo / Loki]
group 平台: mp-server 集群 N 实例, PostgreSQL 17 唯一真相源, Redis 7 缓存 / 限流 / 集群注册, S3 / MinIO 包存储, Typesense / Meilisearch, DuckDB 本地 / ClickHouse 集群
```

部署形态照搬 ADR-0001：一个二进制、N 个无状态实例、集群共享状态在 Redis、PostgreSQL 是唯一真相源。搜索索引与分析库都是投影，可从 PostgreSQL 重建。

## N 可插拔后端支持类型

全部照搬 agent-base `crates/backend` 的 cargo feature + 运行期环境变量模式：默认构建只含 PostgreSQL；启用 feature 才编译对应后端；运行期用 `*_BACKEND` 选择。

| 类别 | 默认 | 可选 | 选择方式 | 抽象 / 来源 |
|---|---|---|---|---|
| 权威数据库 | PostgreSQL 17（diesel 2.3，r2d2） | ScyllaDB 5.4（ADR-0022，仅仓储层，PG 仍权威） | feature `scylla-backend`，`DATABASE_BACKEND=diesel \| scylla` | `repository/traits.rs` 33 个 trait，`DatabaseManager` |
| 缓存 / 共享状态 | 进程内 moka | Redis 7 单节点 / 哨兵 / 集群 | feature `redis-cache`，`RedisConfig::from_env` | `src/cache` `UnifiedRedisClient` |
| 对象存储 | 本地文件系统 | S3 代理（服务端中转）、S3 直连（预签名） | feature `s3-storage`，配置 `config/{local_storage,proxy_s3,direct_s3}.toml` | `src/storage` `StorageBackend` trait |
| 消息总线 | Basu 进程内 + PostgreSQL outbox | NATS | feature `mq-nats`，`MQ_BACKEND=basu \| nats` | `src/mq` `MqBackend` |
| 搜索引擎 | 关闭（PG `ILIKE` 兜底） | Typesense、Meilisearch | feature `search-typesense` / `search-meilisearch`，`SearchConfig.default_engine` | `src/search` `SearchEngineAdapter` |
| 向量嵌入 | 关闭 | LocalHttp、OpenAI | feature `search-embedding-openai`，`EmbeddingConfig.backend` | `src/search/embedding` |
| 统计分析 | None | DuckDB（单实例本地）、ClickHouse（集群） | feature `analytics-duckdb` / `analytics-clickhouse`（需恢复），`ANALYTICS_BACKEND=duckdb \| clickhouse \| none` | `src/analytics` `AnalyticsWriter / Reader` |
| 审计日志 | 数据库 | 文件、Quickwit | `AUDIT_BACKEND` | `src/audit/{db_audit,file_audit,quickwit}.rs` |
| IM 协议存储（feature `im`） | PostgreSQL `ab_im` schema | ScyllaDB（ADR-0022，parity 检查） | `PROTOCOL_STORAGE_BACKEND=postgres`，`DATABASE_BACKEND` | `im-protocol` feature `server-storage-postgres`，`repository/scylla_impl` |
| 推送通道（feature `im`） | 无 | APNs、FCM、Harmony Push | ADR-0010 | `updates/`、`device_token_endpoint_outbox` |
| 可观测 | 控制台 + 滚动文件 JSON | OTLP（OTel Collector） | feature `otel` | `tracing_setup.rs`、`crates/infra/observability` |

规则照搬 agent-base：PostgreSQL 承担 RLS、事务 outbox、权威状态；其他后端都是缓存或投影，不做真相源；两种数据库实现同一组 trait，`storage-parity-check` 在 CI 强制同步。`cargo deny` 禁 sqlx、sea-orm、openssl-sys。

## O 搜索引擎与小程序搜索

**用途**：终端用户在宿主 App 内搜小程序；租户 / 平台在控制台搜小程序、开发者、版本。

| 项 | 设计 | 来源 |
|---|---|---|
| 适配器 | `SearchEngineAdapter`：连接 / 健康、索引管理、文档 CRUD、`search`、`vector_search`、`hybrid_search` | `src/search/traits.rs` |
| 引擎 | Typesense（默认推荐，单二进制、中文分词好）或 Meilisearch；两者同 trait，运维后台可切换 | `typesense_impl.rs`、`meilisearch_impl.rs` |
| 索引划分 | 每租户一个索引 `miniapps_{tenant_id}`；控制台用 `orgs_{tenant_id}`、`versions_{tenant_id}`；平台跨租户检索走别名聚合 | 新增 |
| 文档结构 | `{id, tenant_id, app_id, name_{locale}, description_{locale}, category, tags, host_app_ids[], listing, version_name, rating, launch_30d, updated_at}` | 新增 |
| 多语言 | `whatlang` 自动检测查询语言，按 `MultilingualConfig.supported_languages` 选字段；每语言一组 `name_zh / name_en / name_ja` 字段 | `src/search/multilingual/{detector,tokenizer}.rs` |
| 过滤安全 | 服务端拼接 `tenant_id` 与 `host_app_id` 过滤，用户参数只能是白名单字段；`filter_safety` 拒绝注入 | `src/search/filter_safety.rs` |
| 写入 | 发布 / 下架 / 元数据变更写 `search_outbox`，索引 worker 消费；删除带 generation 防旧文档回灌 | agent-base 28 章 §搜索与分析 |
| 重建 | `mp-server index rebuild --tenant` 从 PostgreSQL 全量重建；有水位与墓碑屏障 | 同上 |
| 向量 / 混合 | 企业版开启：描述向量化（LocalHttp 或 OpenAI 嵌入），`hybrid_alpha` 调权 | `VectorConfig`、`EmbeddingConfig` |
| 终端 API | `GET /v1/dist/search?host=…&q=…&lang=&cursor=`：只返回本宿主 App 已上架小程序，排序 = 相关度 × 近 30 天启动量 | 新增 |
| 兜底 | 未启用搜索引擎时控制台走 PG `ILIKE` + `pg_trgm`，终端搜索返回 `SearchDisabled`（3500） | 新增 |

```rust title="mp-search · 终端搜索请求映射 · sketch"
let req = SearchRequest {
    index_name: format!("miniapps_{tenant_id}"),
    query: q,
    language: detect_language(&q).or(tenant.default_locale),
    filters: Some(format!("listing:=listed && host_app_ids:=[{host_app_id}]")), // 服务端拼接
    sort_by: Some(vec![SortBy::desc("_text_match"), SortBy::desc("launch_30d")]),
    page, per_page: 20,
    vector_query: None, hybrid_search: tier.vector_enabled, hybrid_alpha: Some(0.3),
    highlight_fields: Some(vec!["name".into()]),
};
```

## P 国际化（i18n）

三层：后端消息、前端界面、业务数据。

| 层 | 机制 | 来源 |
|---|---|---|
| 后端消息 | `I18n::new("locales")` 加载 `locales/{zh-CN,en-US,ja-JP}.toml`，分 `[error] [success] [validation]`；`I18nMiddleware` 解析 `Accept-Language`，错误响应 `message` 按请求语言本地化，`error_key` 不变 | `src/i18n/mod.rs`、`src/middleware/i18n.rs` |
| 语言协商 | 顺序：`?lang=` → 用户偏好 `users.locale` → `Accept-Language` → 租户默认语言 → 平台默认 `zh-CN` | 新增顺序，解析函数复用 `parse_accept_language` |
| 新增词条 | 3000 段错误码全部加 `miniapp.*`、`review.*`、`release.*`、`dist.*` 键到三个 toml | 新增 |
| 前端界面 | soybean v2.3 vue-i18n 11，`src/locales/langs/{zh-cn,en-us}`；新增 `ja-jp`；四个应用共享 `web/packages/locales` | soybean `src/locales` |
| 租户覆盖 | 租户可在设置里覆盖前端词条（品牌用语）与通知模板；`tenant_i18n_override(tenant_id, locale, key, value)` | 新增 |
| 业务数据 | 小程序名称 / 简介 / 类目名 多语言：`miniapp_i18n(miniapp_id, locale, name, description)`；清单 `name` 按设备语言返回；搜索索引每语言一组字段 | 新增 |
| 通知 | 邮件 / Webhook 模板按收件人语言渲染 | 新增 |
| 时间 / 数字 | API 一律 RFC 3339 UTC；前端按 locale 格式化 | ADR-0017 |

`SUPPORTED_LOCALES` 常量改为从 `platform_settings.locales` 读取，租户在套餐 `max_locales` 内启用子集。

## Q 数据统计分析（DuckDB / ClickHouse）

**原则**（照搬 agent-base 28 章）：分析库不是财务或业务真相；事件先写持久 outbox 再异步 flush；DuckDB 是单实例本地库，不作集群共享存储；ClickHouse 是集群投影。

```flow LR
[mp-server 请求处理] -> [(analytics_outbox PG 表)]: 同事务写入
[(analytics_outbox PG 表)] -> [analytics worker]: 批量拉取，去重
[analytics worker] -> {ANALYTICS_BACKEND?}
{ANALYTICS_BACKEND?} -> [(DuckDB 本地文件)]: duckdb，单实例
{ANALYTICS_BACKEND?} -> [(ClickHouse 集群)]: clickhouse，N 实例
{ANALYTICS_BACKEND?} -> [丢弃]: none
[(DuckDB 本地文件)] --> [AnalyticsReader]
[(ClickHouse 集群)] --> [AnalyticsReader]
[AnalyticsReader] -> [开发者 / 租户 / 运营看板]
[宿主 App 事件上报 POST /v1/dist/events] -> [mp-server 请求处理]
```

| 项 | 设计 | 来源 |
|---|---|---|
| trait | `AnalyticsWriter{write, write_batch}`、`AnalyticsReader{query_dau, query_mau, query_dau_trend, query_registration_stats}`，新增 `query_launches`、`query_update_funnel`、`query_version_distribution`、`query_retention` | `src/analytics/traits.rs` |
| 事件 | 保留 `UserActivity / UserRegistration / UserLogin`；新增 `MiniAppLaunch{tenant_id, host_app_id, app_id, version_code, device_hash, scene, locale}`、`UpdateCheck`、`UpdateDownloaded`、`UpdateApplied`、`UpdateFailed{reason}`、`ReviewDecided`、`ReleaseCreated` | `src/analytics/models.rs` 扩展 |
| 入口 | `AnalyticsManager` 的 `mpsc` 通道改为先落 `mp_analytics.analytics_outbox`，worker 用 PG lease 互斥，flush 有界；`ANALYTICS_BACKEND=duckdb \| clickhouse \| none` | `src/analytics/mod.rs` |
| DuckDB | feature `analytics-duckdb`，`duckdb` crate（bundled）；文件 `data/analytics/{tenant_shard}.duckdb`；适合单实例、本地部署、租户数少；查询直接 SQL；夜间导出 Parquet 到 S3 | 实现需从 UakWeb 取回或按 trait 重写 |
| ClickHouse | feature `analytics-clickhouse`，`clickhouse` crate；表 `mp_events` `ENGINE=MergeTree PARTITION BY toYYYYMM(ts) ORDER BY (tenant_id, app_id, event, ts)`（按月分区，避免租户 × 月分区爆炸）；物化视图 `mp_dau_mv`、`mp_launch_mv`；TTL 按套餐 `analytics_retention_days` | 同上；legacy `BE/docker-compose.yml` 已有 clickhouse 8123 / 9000 |
| 同步规则 | 两个实现共用契约测试 `analytics_contract_test`，同一组断言在 DuckDB 与 ClickHouse 上执行 | 照搬 `storage_parity_contract` 模式 |
| 迁移 | 运营后台"切换到 ClickHouse"任务：DuckDB 导出 Parquet → S3 → ClickHouse `INSERT FROM s3()`；切换期间双写 | 新增 |
| 隔离 | 查询必带 `tenant_id`；开发者只能查本组织 `app_id`；平台可跨租户 | `AnalyticsReader` 签名已有 `tenant_id` |
| 看板指标 | DAU / MAU、启动次数、新增设备、更新检查→下载→应用漏斗、更新失败原因、版本分布、留存（1 / 7 / 30）、审核时长、发布频次 | 新增 |
| 导出 | 租户 / 平台导出 CSV；企业版开放只读 SQL（ClickHouse 只读用户，行级 `tenant_id` 视图） | 新增 |
| 隐私 | 事件只存 `device_hash`（宿主稳定设备 id 的 HMAC），不存宿主用户 id；日志脱敏走 ADR-0014 | `crates/infra/observability` |

```sql title="ClickHouse mp_events · sketch"
CREATE TABLE mp_events (
  ts DateTime64(3), tenant_id UUID, host_app_id UUID, app_id String,
  event LowCardinality(String), version_code UInt32, device_hash FixedString(32),
  scene UInt16, locale LowCardinality(String), reason LowCardinality(String)
) ENGINE = MergeTree
PARTITION BY toYYYYMM(ts)
ORDER BY (tenant_id, app_id, event, ts)
TTL ts + INTERVAL 90 DAY;
```

## R 服务端模块划分与代码搬迁对照

```tree list
mp-platform/
  Cargo.toml | workspace，resolver 2，diesel only，cargo deny 禁 sqlx / sea-orm
  rust-toolchain.toml | 1.96.0，照搬
  crates/
    mp-server/ | 二进制。搬 backend/src/{main.rs,cli,config,middleware,tracing_setup,monitoring,observability,cluster}
    mp-kernel/ | 搬 backend/src/errors（ErrorCode、SuccessResponse、PagedResponse）+ i18n/ + locales/ + ids/time
    mp-infra/ | 搬 backend/src/{db.rs,repository/{traits,error},diesel_impl/tenant_tx.rs,cache/,storage/,mq/,audit/} + outbox
    mp-identity/ | 搬 services/{auth,user,tenant,menu,casbin_adapter}.rs、api/{auth,user,tenant,menu,casbin}.rs、middleware/{auth,tenant,casbin}.rs
    mp-saas/ | 新增：tenant_plan、quota、tenant_settings、tenant_application、custom_domain、branding
    mp-developer/ | 新增：developer_org、member、invite、入驻审批
    mp-miniapp/ | 新增：miniapp registry、version、package 校验、app-config.json 解析、miniapp_i18n
    mp-review/ | 新增：两级 review ticket、decide、抽审、自审拦截
    mp-release/ | 新增：release 槽、version_code 铸造、rollout、rollback、listing
    mp-dist/ | 新增：manifest、终端搜索、host session、事件上报
    mp-auth/ | 新增：OAuth 2.0 / OIDC 授权服务器（authorize / token / introspect / revoke / userinfo / jwks）、consent、scope 目录、开放 API /v1/open；表搬设计稿 0017 / 0018（authorization_code、access_token、refresh_family、device_key、mfa_challenge、sign_in_throttle）
    mp-im/ | 可选 feature `im`：搬 backend/src/messaging + im-protocol（wire2、protobuf、协议服务 8081）+ updates/push，收窄为客服 / 通知会话
    mp-search/ | 搬 backend/src/search（traits、config、typesense_impl、meilisearch_impl、multilingual、filter_safety、embedding）+ 索引 worker
    mp-analytics/ | 搬 backend/src/analytics/{traits,models,mod} + 恢复 duckdb_impl / clickhouse_impl + outbox worker
    mp-notify/ | 新增：邮件 / Webhook outbox，参考 0017_developer_webhook_*
    infra/migrations/ | 搬 crates/infra/migrations（ab-migrations → mp-migrations，lock 哈希门禁）
    infra/observability/ | 搬 crates/infra/observability（ADR-0014 脱敏层）
  db/
    migrations/ | diesel，每域一个 PG schema：mp_platform、mp_identity、mp_saas、mp_developer、mp_miniapp、mp_review、mp_release、mp_dist、mp_search、mp_analytics、mp_audit
    roles.sql | 搬，角色名 ab_ → mp_
    rls.sql | 搬
  tools/mp-migrate/ | 搬 tools/ab-migrate
  cli/mp-cli/ | Node：包装 @dimina/compiler 的 dmcc build，校验，上传，提审
  sdk/
    core/ | mp-sdk-core：fork crates/uakweb-sdk-core 全部模块；feature file、media、ffmpeg-linked、updates、im、im-group、p2p、p2p-iroh、animation、e2ee
    ui-kit/ | 登录 / 授权同意 / 我的授权 原生页面（Android / iOS / Harmony / Web）
    bindings-ffi/ | 搬 sdk/bindings-ffi：UniFFI 0.28 → Kotlin / Swift，Dart C ABI
    bindings-wasm/ | 搬 sdk/bindings-wasm：wasm-bindgen → TS，供 dimina Web 容器
    bindings-harmony/ | 新建：C ABI → NAPI 壳，ArkTS 包装
    platforms/ | 搬 sdk/platforms/{android,ios,flutter,desktop}：壳工程 + dimina ext 模块 + PlatformMediaProcessor 原生实现
    server-sdk/ | @mp/server-sdk（Node）：验 token、调开放 API、验 Webhook 签名
    console-sdk/ | @mp/console-sdk：fork frontend/packages/{sdk,api-client}；wasm 加载、多实例、HttpClientService 回退、useSdk / useAuth / useMenus / useAccessCodes / useList / useMutation
  scripts/gen-sdk.mjs | 从 docs/contracts/catalog.json + OpenAPI 生成 management Rust 方法、serde DTO、TS 类型、权限码
    miniapp-js/ | npm 包 @mp/miniapp-sdk：封装 wx.extBridge / extOnBridge 为 Promise API，兼容 wx.login / wx.authorize / wx.getUserInfo
  web/
    developer/ | soybean-admin 开发者平台
    tenant/ | soybean-admin 租户管理平台
    operations/ | soybean-admin 平台运营后台
    website/ | 官网 + 文档
    shared/ | 角色、按钮码、OpenAPI 类型、locales
  deploy/ | 搬 deploy/local（加 typesense、clickhouse profile）与 deploy/observability
  docs/ | adr/、product/PRD-*、detailed-design/、contracts/catalog.json
```

第一刀不要先拆 crate。先把 `crates/backend` 整体复制为 `mp-server`，按下表删减，跑通已有测试，再按域拆。IM 相关代码第一刀只加 `#[cfg(feature = "im")]` 门，不删。

| backend 目录 | 处置 | 理由 |
|---|---|---|
| `src/messaging/`、`src/api/messages.rs`、`configure_integrated_messaging` | warn 保留，移入 `mp-im`，feature `im` 默认关闭 | 开放能力 IM，P7 启用 |
| `src/api/admin_impl/{chats,messages,reports,moderation,protocol}.rs` | warn 保留在 `mp-im`，feature `im` | IM 运营与审核 |
| `src/api/admin_impl/{channels,join_requests,matchmaking,feed}.rs` | no 删除 | 社交功能不在范围 |
| `src/api/{assistant,contacts,billing}.rs` | no 删除，billing 后期回搬 | 不在 v1 |
| `src/p2p/`、feature `p2p` | no 删除 | 无 |
| 依赖 `im-protocol` | warn optional，仅 feature `im` 链接 | 协议服务与 wire2 |
| 依赖 `uakweb-sdk-core`（backend dev-dependency） | no 删除 | SDK 内核改在 `sdk/core` 独立 fork |
| `src/repository/scylla_impl/`、feature `scylla-backend` | warn 保留但默认关闭 | 可选后端，同 ADR-0022 |
| `src/errors/`、`src/config/`、`src/middleware/`、`src/i18n/`、`locales/` | ok 保留 | 协议、i18n、横切 |
| `src/search/`、features `search-*` | ok 保留 | 小程序搜索 |
| `src/analytics/`（traits / models / mod） | ok 保留并恢复两个实现 | 统计分析 |
| `src/cache/`、`src/storage/`、`src/mq/`、`src/audit/`、`src/cluster/` | ok 保留 | 可插拔后端 |
| `src/services/{auth,user,tenant,menu,casbin_adapter,file}` | ok 保留 | 身份、租户、权限、文件 |
| `src/repository/{traits,error,diesel_impl/{user,tenant,casbin,menu,file,tenant_tx}}` | ok 保留 | 仓储模式 |
| `src/monitoring/`、`src/observability/`、`tracing_setup.rs` | ok 保留 | 指标、健康、日志 |
| `src/api/admin_impl/{users,analytics,operations}.rs` | ok 保留 | 用户与运营 |
| `migrations/2024-12-23-*`（tenants、users、routers、casbin_rule、menus、files） | ok 保留 | 基础表 |
| `migrations/2026-10-27-*_ab_im_*` | warn 保留，feature `im` 时执行 | IM 表与 `ab_im_rls` |
| `tests/*_postgres_contract_test.rs`（非 IM） | ok 保留并跑通 | 回归保护 |

依赖方向照搬 `rust-workspace.md` §3：`mp-server → 各域 app → domain → mp-kernel`；domain 不依赖 diesel、actix、reqwest、redis。

## S API 协议约定

统一信封与错误码直接用后端已实现的类型，不采用设计稿里尚未落地的 AIP 风格。

```rust title="mp-kernel/src/errors.rs · 搬自 crates/backend/src/errors/mod.rs"
pub struct SuccessResponse<T: Serialize> {
    pub code: i32,            // 0 成功
    pub message: String,      // 按 Accept-Language 本地化
    pub data: Option<T>,
}
pub struct ErrorResponse {
    pub code: i32,            // ErrorCode as i32
    pub error_key: String,    // i18n key，如 "miniapp.package_invalid"
    pub message: String,
    pub details: Option<serde_json::Value>,
    pub request_id: String,   // 新增：对齐 agent-base 设计稿
}
pub struct PagedResponse<T: Serialize> {
    pub code: i32, pub message: String,
    pub data: Vec<T>,
    pub pagination: Pagination { page, page_size, total, total_pages },
}
```

| 约定 | 规则 | 来源 |
|---|---|---|
| 路径 | `/api/v1/dev/...` 开发者面、`/api/v1/tenant/...` 租户面、`/api/v1/admin/...` 运营面、`/api/v1/public/...` 匿名、`/v1/dist/...` SDK 分发面、`/oauth2/*` 与 `/.well-known/*` 授权中心（标准路径，不加版本）、`/v1/open/...` 开发者服务器开放 API | backend 前缀 `/api/v1` + admin 子前缀；RFC 8414 |
| 动作型接口 | `POST /resource/{id}:verb`，如 `:submit-review`、`:decide`、`:rollback`、`:rotate-key` | 设计稿 `detailed-design/api/openapi/developer.yaml` |
| 分页 | 控制台 `page` / `page_size`（默认 20，上限 200）+ `total`；分发面 `cursor` / `limit` / `next_cursor` | backend `PagedResponse`；设计稿 ADR-0017 |
| 幂等 | 所有 mutation 带 `request_id`；同 key 不同参数返回 `RequestConflict` | 设计稿 03 章 |
| 乐观锁 | 更新带 `expected_revision`，过期返回 `RevisionConflict` | 设计稿 03 章 |
| 限流 | `HttpRateLimiter` 60s / 120 次；租户级限流按套餐；响应头 `RateLimit-*`、`Retry-After` | backend `middleware` + ADR-0017 |
| 鉴权头 | `Authorization: Bearer <jwt>`；运营面另校验 `X-Tenant-Id`；分发面 `X-Host-Key` + HMAC 签名（`code2session` 例外，用 AppSecret）；SDK 设备会话 `Authorization: Device mpdv_…` | backend `AuthMiddleware`；中间件执行顺序 Auth → TenantIsolation |
| 语言 | `Accept-Language` 或 `?lang=`；响应头 `Content-Language` | backend `I18nMiddleware` |
| 时间 / ID | RFC 3339 UTC；主键 `uuid_v7()`；对外 ref 前缀 `mp_app_`、`mp_ver_`、`mp_rel_`、`mp_tnt_` | ADR-0016、`0000_platform` |

错误码在已有 1000–2000 段之上新增 3000 段：

| 码 | 名 | HTTP | 可重试 | 含义 |
|---|---|---|---|---|
| 1100 / 1101 / 1103 | AuthFailed / TokenExpired / PermissionDenied | 401 / 401 / 403 | 否 | 已有 |
| 1300–1303 | TenantNotFound / Suspended / AccessDenied / Inactive | 403 / 404 | 否 | 已有 |
| 1304 | TenantQuotaExceeded | 403 | 否 | 新增：套餐配额超限，`details.quota` |
| 3000 / 3001 / 3002 | MiniAppNotFound / Suspended / NameTaken | 404 / 403 / 409 | 否 | 小程序 |
| 3004 | CapabilityNotDeclared | 403 | 否 | 小程序未声明或未获批该开放能力 |
| 3100 / 3101 / 3102 / 3103 | PackageInvalid / TooLarge / AppIdMismatch / VersionStateInvalid | 400 / 413 / 400 / 409 | 否 | 包与版本 |
| 3200 / 3201 / 3202 | ReviewRequired / AlreadyDecided / ReviewerConflict | 409 / 409 / 403 | 否 | 审核 |
| 3203 | PlatformReviewPending | 409 | 否 | 租户已通过，平台复核未完成 |
| 3300 / 3301 / 3302 | ReleaseGateFailed / MiniAppDelisted / NotInRollout | 409 / 404 / 404 | 否 | 发布与分发 |
| 3400 / 3401 / 3402 | HostKeyInvalid / SignatureInvalid / CodeExpired | 401 / 401 / 400 | 否 | 宿主与身份 |
| 3410–3419 | OAuth：InvalidClient / InvalidGrant / InvalidScope / ConsentRequired / TokenRevoked / RefreshReuseDetected / DomainNotAllowed | 401 / 400 / 400 / 403 / 401 / 401 / 403 | 否 | `/oauth2/*` 同时按 RFC 6749 返回 `{error, error_description}` 标准体 |
| 3500 / 3501 | SearchDisabled / SearchUnavailable | 404 / 503 | 否 / 是 | 搜索 |
| 3600 / 3601 | AnalyticsDisabled / AnalyticsUnavailable | 404 / 503 | 否 / 是 | 分析 |
| 3700 / 3701 | FileQuotaExceeded / FileTooLargeForPlan | 403 / 413 | 否 | 文件能力（1600 段 FileNotFound 等沿用） |
| 3800 / 3801 / 3802 | ImDisabled / ImSessionNotAllowed / ImQuotaExceeded | 404 / 403 / 403 | 否 | IM 能力 |
| 3900 / 3901 | RequestConflict / RevisionConflict | 409 | 否 | 幂等与乐观锁 |

## T dimina SDK 对接协议

**原则**：不改 dimina 源码。平台只实现 dimina 已经约定的接口形状；宿主侧全部能力由 `mp-sdk`（Rust 内核 + 绑定，见 U 节）经 ext 模块提供。

| dimina 已有能力 | 平台对接方式 | dimina 文件 |
|---|---|---|
| `updateManifestUrl` 远程清单 | `GET /v1/dist/apps/{appId}/manifest`，返回 `{code,message,data:{appId,name,path,versionCode,versionName,packageUrl,sha256}}`；`name` 按 `lang` 返回多语言 | `android/.../core/RemoteUpdateManager.kt`、`iOS/.../Bundle/DMPRemoteUpdateManager.swift`、`harmony/.../Bundle/DMPRemoteUpdateManager.ets` |
| `installMiniProgram(appId, zipPath)` 宿主托管 | 宿主自行下载 `packageUrl` 后安装；用于离线预置 | `docs/Host-Package-Management.md` |
| `extBridge({module,event,data})` / `extOnBridge` 扩展 | `mp-sdk` 注册模块 `MPAuth`、`MPUser`、`MPFile`、`MPMedia`、`MPStore`、`MPIM`、`MPRequest`、`MPUpdate`；订阅类事件走 `extOnBridge` | `docs/API-Reference.md` 第三方扩展 |
| `wx.login` / `wx.getUserInfo` / `wx.authorize` | dimina 已定义但无原生处理器；`@mp/miniapp-sdk` 把它们映射到 `MPAuth` 的授权码流程，老代码零改动 | `fe/packages/service/src/api/core/open-api/*` |
| `versionCode` 更高才覆盖 | 平台铸造单调递增 `version_code`；回滚铸新号 | `docs/MiniProgram-Update.md` |
| `sha256` 可选校验 | 平台必填 | 同上 |
| 启动参数 `scene`、`referrerExtraData` / `referrerInfo`、`query` | 宿主透传场景值；事件上报带 `scene` | `bean/MiniProgram.kt`、`DMPLaunchConfig` |
| 应用列表 / 搜索 | dimina 原生无；平台提供 `GET /v1/dist/apps?host=…` 与 `GET /v1/dist/search?host=…&q=…` | Web demo `appList.json` |

**清单鉴权（已按 dimina 源码核实）**：dimina 四端都原样 GET `updateManifestUrl`，没有 header 钩子，iOS 与 Web 还会复用旧 URL，所以不能逐次签名。清单 URL 携带长期清单令牌 `mt=mpmt_…`。令牌在设备注册时签发，有效期 30 天，提前 7 天轮换且新旧并存。令牌绑定宿主 App 与设备，可吊销，按令牌与 IP 限流。

**启动前检查**：dimina 清单失败时会继续运行本地包，所以下架与封禁靠 `POST /v1/dist/launch:check` 强制执行。宿主每次启动前调用；`allowed=false` 时 SDK 拒绝启动，需要时调 dimina `uninstallMiniProgram`。它同时返回启动票据 `mplt_`。

**ext 处理器的 appId**：dimina 四端的 ext 处理器都拿不到调用方 appId，但启动 query 四端都能到达 `getLaunchOptionsSync().query`。宿主把启动票据放进启动 query `__mpt`，`@mp/miniapp-sdk` 在每次桥调用中带上，原生端据此反查 appId；Android、Harmony、Web 另用平台自有的 appId 做交叉校验。

```kotlin title="mp-sdk · Android 接入 · sketch"
MpPlatform.init(context, MpConfig(
    hostKey = "hk_xxx", baseUrl = "https://dist.example.com", locale = "zh-CN",
    identity = HostIdentity.Mapped { hostUserTokenProvider() },   // 或 HostIdentity.Native（平台账号，SDK 自带登录 UI）
    modules = setOf(Auth, User, File, Media, Store, Request, Update),  // Im、ImGroup、Animation、P2p 按需加入
))
Dimina.init(context, Dimina.DiminaConfig.Builder().addApiNamespace("mp").build())
MpPlatform.registerExtModules(Dimina.getInstance())      // 一次注册全部 ext 模块
val mp = MiniProgram(appId = "mp_app_abc", name = "示例", path = null,
    updateManifestUrl = MpPlatform.manifestUrl("mp_app_abc"), scene = 1001)   // 带 mt=mpmt_…
MpPlatform.launch(activity, mp)   // 内部先 launch:check，再把 __mpt 票据拼进 path，最后 startMiniProgram
```

## U 开放能力 SDK（mp-sdk）：完整复用 uakweb-sdk-core

**定位**：agent-base 的 SDK 内核整体 fork 为 `mp-sdk-core`，所有模块都迁并开放给小程序，按 cargo feature 裁剪。IM、P2P、动画贴纸、E2EE、媒体 FFmpeg 为可选 feature。小程序经 dimina `extBridge` 调用，dimina 源码不改。控制台走同一内核的 management 面，见 W 节。

```flow TB
[小程序 JS（QuickJS / JSC / Worker）] -> [@mp/miniapp-sdk JS 壳]: Promise API，兼容 wx.login / wx.authorize
[@mp/miniapp-sdk JS 壳] -> [dimina extBridge / extOnBridge]: module=MPAuth / MPFile / MPMedia / MPStore / MPIM / MPP2P / MPRequest
[dimina extBridge / extOnBridge] -> [mp-sdk 绑定层]: registerExtModule
[mp-sdk 绑定层] -> *[mp-sdk-core Rust 内核]: UniFFI Kotlin / Swift · wasm TS · Dart C ABI · C ABI → NAPI（Harmony 自研）
[mp-sdk-core Rust 内核] -> [SDK UI Kit：登录 / 授权同意 / 我的授权]: 原生页面，宿主可换肤
[mp-sdk-core Rust 内核] -> [(本地 Store redb / SQLite / IndexedDB)]: 按 appId 分命名空间
[mp-sdk-core Rust 内核] -> [mp-server 授权中心 /oauth2 + /v1/dist]: HTTPS
[mp-sdk-core Rust 内核] -> [mp-server 文件面 /api/v1/files + S3 签名 URL]: media-http
[mp-sdk-core Rust 内核] --> [mp-server IM 协议服务 :8081]: WSS wire2，feature im
[mp-sdk-core Rust 内核] --> [平台原生媒体处理 PlatformMediaProcessor]: 压缩 / 转码回调，可选 ffmpeg-linked
[mp-sdk-core Rust 内核] --> [同宿主其他设备 / 小程序实例]: P2P（iroh / 局域网发现），feature p2p
group 宿主 App 进程: dimina extBridge / extOnBridge, mp-sdk 绑定层, mp-sdk-core Rust 内核, SDK UI Kit：登录 / 授权同意 / 我的授权, 本地 Store redb / SQLite / IndexedDB, 平台原生媒体处理 PlatformMediaProcessor
```

**模块迁移对照**（来源 `crates/uakweb-sdk-core/src`，约 15 万行）：

| uakweb-sdk-core 模块 | mp-sdk-core | feature | 小程序 API（`@mp/miniapp-sdk`） | ext 模块 | 服务端 |
|---|---|---|---|---|---|
| `auth.rs`（AuthManager：login、login_with_token、refresh、logout_all_devices、MFA、AuthEventListener） | `auth/` 改为 OAuth 2.0 客户端 + 平台账号登录 | 核心 | `mp.auth.authorize({scope})`、`mp.auth.login()`（兼容 `wx.login`）、`mp.auth.getAuthorizations()` | `MPAuth` | `/oauth2/*`（V 节） |
| `data_models.rs`、`callbacks.rs`、`config.rs`、`error(s).rs`、`time.rs`、`lock.rs`、`traits.rs`、`platform_adapter.rs` | 同名 | 核心 | — | — | — |
| `api_client.rs`、`transport_manager.rs`、`secure_connection.rs`、`crypto.rs` | 同名 | 核心 | `mp.request({url})` 受信请求：SDK 自动附带用户 access token | `MPRequest` | 开发者服务器（白名单域名） |
| `api_client.rs` + 设计稿 `ab-sdk-management` + `frontend/packages/sdk` 的 `AdminManagementService` | `management/`（dev / tenant / ops namespace，catalog 生成） | `management`（宿主构建关闭，控制台 wasm 开启） | 不对小程序开放 | — | `/api/v1/{dev,tenant,admin}`（W 节） |
| `file_manager.rs`、`file_client*.rs`、`file_transfer.rs`、`file_resource_task.rs`、`file_models.rs`、`file_protocol_client.rs`、`file/` | `file/` | `file`（默认开） | `mp.file.upload / download / cache / query`，分片、续传、进度、秒传 | `MPFile` | `services/file.rs`、`storage/`、`/api/v1/files/*`、签名 URL |
| `app_kv.rs`、`storage/`、`storage_manager/`、`storage_layout.rs`、`cache.rs`、`migrations/` | `store/` | 核心 | `mp.store.get / set / query / clear` | `MPStore` | 无 |
| `media/{composition,types,ffmpeg}.rs`、`PlatformMediaProcessor`、`PlatformMediaCompositionProcessor` | `media/` | `media`（默认开）；`ffmpeg-linked` 可选 | `mp.media.compressImage / compressVideo / transcode / compose`，无 FFmpeg 时走平台原生编解码回调 | `MPMedia` | 无；产物经 `MPFile` 上传 |
| `updates/`、`updates/update_applier` | `updates/` | `updates` | 事件上报 `mp.track()`；清单仍由 dimina 原生拉取 | `MPUpdate` | `/v1/dist/*` |
| `messaging_client.rs`、`sync_manager.rs`、`im_protocol_adapter.rs`、`transport/`、`conversations.rs`、`dialog_id.rs`、`integrated_sdk.rs` | `im/` | `im`（默认关） | `mp.im.open / send / onMessage / dialogs`，客服与通知会话 | `MPIM` | `mp-im`：协议服务 8081、`ab_im` |
| `group_channel_session/`、`group_channel_session.rs` | `im/group` | `im-group` | `mp.im.group.*` | `MPIM` | 同上 + moderation |
| `animation/{manager,player,cache,source,backend,rlottie_backend}`、贴纸（`sticker`、`MediaTask`） | `animation/`、`sticker/` | `animation`（默认关，含 rlottie 后端） | `mp.media.animation.load / play / cache`（Lottie / rlottie / APNG）、`mp.media.sticker.packs / send`；贴纸包由租户或开发者在控制台上传 | `MPMedia` | `/v1/open/stickers`、贴纸包存对象存储 |
| `p2p/{discovery,storage,transport}`、`P2pChatService`、`P2pDiscoveryService`、`P2pMailboxSyncSummary` | `p2p/` | `p2p`（默认关），`p2p-iroh` 可选 | `mp.p2p.discover()`、`mp.p2p.connect(peerId)`、`mp.p2p.send / onMessage`、`mp.p2p.mailbox.sync()`：同宿主设备间、同小程序实例间直连；仅 Native，Web 不支持 | `MPP2P` | 无（信令可经 IM 协议服务，feature `im`） |
| E2EE（`src/e2ee`，agent-base S2 已删；`crypto.rs`、`secure_connection.rs`、`E2eeMetricsSnapshot` 保留） | `e2ee/` | `e2ee`（默认关） | `mp.im.open({encryption:'e2ee'})`、`mp.p2p` 默认 E2EE；E2EE 会话不进搜索、不进审核原文 | `MPIM` / `MPP2P` | 协议 `encryption_mode = e2ee`；服务端只转发密文（ADR-0012 的 reserved 位启用） |
| `sdk_api/`、`bin/` | 测试与工具 | — | — | — | — |

| 绑定 / 平台 | 来源 | 处置 |
|---|---|---|
| Kotlin / Swift | `sdk/bindings-ffi`（UniFFI 0.28，`api.udl` 2555 行，含 `P2pChatService`、`P2pDiscoveryService`、`AnimationManager`） | 整体搬；p2p / animation 接口按 feature 条件导出（`udl_filter.rs` 已有过滤机制） |
| Dart | `sdk/bindings-ffi/src/dart_c_abi.rs`、`sdk/bindings-dart`、`sdk/platforms/flutter` | 搬，供 Flutter 宿主 |
| Web | `sdk/bindings-wasm`（wasm-bindgen + TS，`sqlite-wasm-rs` / IndexedDB） | 搬，供 dimina Web 容器 |
| Harmony | 无 | 新建 `bindings-harmony`：复用 `dart_c_abi.rs` 模式导出 C ABI，NAPI 壳 + ArkTS 包装 |
| 壳工程 | `sdk/platforms/{android,ios,desktop}` | 搬，加 dimina ext 模块注册 |
| 媒体原生实现 | Android MediaCodec、iOS AVFoundation、Harmony AVCodec 实现 `PlatformMediaProcessor` | 新写；`ffmpeg-linked` 仅桌面 / 服务端或宿主自带 FFmpeg 时启用 |

| 边界 | 规则 |
|---|---|
| 能力声明与审核 | 小程序在 `app.json` 的 `ext.mpCapabilities` 声明 `file` / `media` / `store` / `im` / `p2p` / `animation` / `e2ee` / `request`，申请 scope 列表；审核阶段确认；未声明返回 `CapabilityNotDeclared`（3004） |
| 小程序间隔离 | Store 命名空间、文件路径 `files/{tenant}/{app_id}/`、IM 会话、授权记录都带 `appId`；同一宿主内两个小程序互不可见 |
| 凭据 | 客户端只持用户 access / refresh token（按 appId 隔离的 token 族）；AppSecret 永不进客户端；SDK 只含 realtime 与 media-http 面，不含 management 面（doc 12） |
| 不跨面降级 | WSS 失败不改走 HTTP 发消息；文件走签名 URL，不携带 IM token |
| 配额 | 文件、媒体任务、消息量按套餐计量，超限返回 `TenantQuotaExceeded`（1304） |
| 包体积 | 核心 + file + media 估 6–9 MB；`im`、`p2p`（iroh 约 +3 MB）、`animation`（rlottie 约 +1 MB）、`ffmpeg-linked` 另计；按 feature 裁剪，首版实测 |
| P2P 边界 | 仅同租户、同宿主 App、已互相授权的设备 / 用户可直连；peer 身份由授权中心签发的设备证书绑定；Web 端无 P2P |
| E2EE 边界 | E2EE 会话与 IM 审核、搜索、客服机器人互斥；租户可在授权策略里禁用；营销文案只在 feature 启用时才可宣称 |
| 异步 | 绑定层不得用同步 block_on 堵 UI 线程（doc 29 §3）；extBridge 回调在 SDK 线程完成后投递 |

```ts title="@mp/miniapp-sdk · 小程序侧用法 · sketch"
import mp from '@mp/miniapp-sdk'           // 内部封装 wx.extBridge / wx.extOnBridge
const { code, codeVerifier } = await mp.auth.authorize({ scope: ['openid', 'profile', 'file.write'] })
await mp.request({ url: 'https://api.dev.com/session', method: 'POST', data: { code, codeVerifier } })
const small = await mp.media.compressImage({ path, quality: 0.7 })
const file = await mp.file.upload({ path: small.path, onProgress: p => console.log(p) })
await mp.store.set('draft', { fileId: file.id })
const s = await mp.im.open({ type: 'support' }); s.onMessage(render); await s.send({ text: '你好' })
const peer = await mp.p2p.connect(await mp.p2p.discover()[0].peerId)   // 同宿主设备直连，默认 E2EE
await peer.send({ sticker: (await mp.media.sticker.packs())[0].items[0].id })
```

## V 身份与授权中心（平台为小程序提供 OAuth 2.0 / OIDC）

**定位**：平台是租户内所有小程序的授权服务器与身份提供方。开发者在开发者平台登记自己的服务器，不用自建登录、授权、token 刷新、撤权；用户在 SDK 内统一登录、同意授权、管理已授权小程序。

**角色映射（RFC 6749）**：

| OAuth 角色 | 本平台 | 说明 |
|---|---|---|
| 资源所有者 | 终端用户 `mp_user` | 来源二选一。宿主映射：宿主 App 自有登录态换 `host_user_token`。平台原生账号：SDK 自带注册 / 登录 UI，手机 / 邮箱 + 口令或验证码，复用 `AuthManager` 与 `mfa_challenge` |
| 授权服务器 | `mp-server` 授权中心 `/oauth2/*`，每租户一个 issuer `https://auth.{tenant}.example.com` | 复用设计稿表 `authorization_code`（code 只存 hash，S256 PKCE，60s TTL）、`access_token`（hash，15 分钟，绑定 audience）、`refresh_family`（generation 轮换，重用即吊销整族）、`device_key`、`sign_in_throttle` |
| 客户端 | 小程序 = 一个机密客户端，`client_id = appId`；公开部分在 SDK（PKCE），机密部分在开发者服务器（`client_secret` 或 `private_key_jwt`） | 开发者平台登记 `redirect_uri`、服务器域名、JWKS、token 端点认证方式、申请 scope |
| 资源服务器 | 平台开放 API `/v1/open/*`（用户资料、文件、IM、通知）与开发者自己的服务器 | 开发者服务器用 `/oauth2/introspect` 或 JWKS 验证 token |
| 用户代理 | `mp-sdk` + SDK UI Kit（同意页、登录页、我的授权） | 原生页面；宿主可换肤；不在 WebView 里跑授权页 |

**授权码 + PKCE 主流程**：

```sequence num
participants: 小程序 JS, mp-sdk(宿主内), 用户, mp-server 授权中心, 开发者服务器
小程序 JS -> mp-sdk(宿主内): mp.auth.authorize({scope:[openid, profile, file.write]})
mp-sdk(宿主内) -> mp-sdk(宿主内): 确认用户会话（宿主映射或平台账号登录 UI）；生成 PKCE verifier / challenge
mp-sdk(宿主内) -> mp-server 授权中心: POST /oauth2/authorize（client_id=appId, scope, code_challenge, device_session）
mp-server 授权中心 --> mp-sdk(宿主内): 需要同意的 scope 列表（已同意的直接跳过）
mp-sdk(宿主内) -> 用户: SDK UI Kit 同意页（小程序名、图标、scope 说明）
用户 --> mp-sdk(宿主内): 同意 / 拒绝
mp-sdk(宿主内) -> mp-server 授权中心: POST /oauth2/authorize:consent（granted scopes）
mp-server 授权中心 --> mp-sdk(宿主内): code（60 秒，一次性）
mp-sdk(宿主内) --> 小程序 JS: {code, codeVerifier}
小程序 JS -> 开发者服务器: 任意自定义请求携带 code + codeVerifier
开发者服务器 -> mp-server 授权中心: POST /oauth2/token（grant_type=authorization_code, code, code_verifier, client_secret）
mp-server 授权中心 --> 开发者服务器: {access_token mpat_, refresh_token mprt_, id_token(JWT: openid, unionid), scope, expires_in}
开发者服务器 -> mp-server 授权中心: GET /oauth2/userinfo 或 /v1/open/users/me
开发者服务器 --> 小程序 JS: 开发者自己的会话
```

| 端点 | 用途 | 认证 |
|---|---|---|
| `GET /.well-known/openid-configuration`、`/.well-known/jwks.json` | 每租户 issuer 发现与公钥 | 匿名 |
| `POST /oauth2/authorize`、`:consent` | SDK 发起授权、提交同意 | 设备会话（`device_key`） |
| `POST /oauth2/token` | `authorization_code`、`refresh_token`、`client_credentials`（小程序服务端自身身份，无用户） | `client_secret_basic` 或 `private_key_jwt` |
| `POST /oauth2/introspect`、`/oauth2/revoke` | 开发者服务器验 token、撤 token | 客户端凭据 |
| `GET /oauth2/userinfo` | OIDC 标准用户信息（按 scope 裁剪） | 用户 access token |
| `GET /v1/open/users/me`、`/v1/open/users/{openid}` | 扩展资料、手机号（需 `phone` scope 与二次确认） | 用户 access token |
| `POST /v1/open/files:presign`、`GET /v1/open/files/{id}` | 开发者服务器读写用户经 SDK 上传的文件 | 用户或客户端 token，scope `file.*` |
| `POST /v1/open/im/messages:send`、`/v1/open/notify:send` | 向用户的小程序会话发消息 / 通知（需 `im.session` scope，feature `im`） | 客户端 token |
| `GET /v1/open/authorizations`、`DELETE /v1/open/authorizations/{id}` | 用户管理已授权小程序（SDK"我的授权"页与账户 H5 共用） | 用户会话 |
| `POST /v1/dist/auth/code2session` | 兼容微信语义的快捷路径：等价于 scope=`openid` 的授权码换取，不弹同意页 | AppSecret |

| scope | 含义 | 同意页 | 租户可禁用 |
|---|---|---|---|
| `openid` | 本小程序 `openid` | 否（静默） | 否 |
| `unionid` | 同一开发者组织下的 `unionid` | 否 | 是 |
| `profile` | 昵称、头像、语言 | 是 | 否 |
| `phone` / `email` | 手机号 / 邮箱 | 是，每次确认 | 是 |
| `file.read` / `file.write` | 读写用户在本小程序的文件 | 是 | 否 |
| `store.sync` | 云端同步本小程序 Store | 是 | 是 |
| `im.session` | 与用户建立客服 / 通知会话 | 是 | 是（需 `im_tier`） |
| `p2p` | 与其他设备 / 用户直连 | 是 | 是 |
| `offline_access` | 签发 refresh token | 是 | 是 |

**token 与会话规则**（照搬 `security/authn-authz.md`）：

- access token 不透明，`mpat_` 前缀，32 字节 CSPRNG，服务端只存 SHA-256，15 分钟，绑定 `(tenant, app_id, user, scope)`。
- refresh token `mprt_`，`refresh_family_id + generation`，30 天滑动、90 天上限；重用旧 generation 则吊销整族并 webhook 通知。
- id_token 为 JWT（RS256，每租户密钥，KMS 托管，ADR-0004），`sub = openid`，`unionid` 作为 claim；开发者服务器用 JWKS 本地验签。
- 同意记录 `consent(user, app_id, scope, granted_at, revoked_at)`；用户撤销 → 该小程序全部 token 立即失效 → webhook `authorization.revoked`。
- 宿主映射用户换号、宿主会话失效 → 平台会话与该用户全部小程序授权一并失效（SEQ 撤销链）。
- 限流与风控：`sign_in_throttle`、设备指纹、异地登录提示，复用 backend 登录限流器。

**开发者服务器对接（在开发者平台配置）**：

| 配置项 | 内容 | 用途 |
|---|---|---|
| 服务器域名白名单 | `request` / `uploadFile` / `downloadFile` / `socket` 四类合法域名（同微信） | `mp.request` 只允许白名单；SDK 自动附带用户 access token（`Authorization: Bearer mpat_…`，仅发往白名单） |
| OAuth 客户端 | `redirect_uri`（服务端回调，可选）、token 端点认证方式、`client_secret` 轮换、`private_key_jwt` 公钥 | `/oauth2/token` 认证 |
| 申请 scope | 勾选并填用途说明 | 审核阶段确认；运行期超范围返回 `invalid_scope` |
| Webhook | URL、签名密钥、订阅事件 | `user.authorized`、`authorization.revoked`、`user.profile.updated`、`file.uploaded`、`im.message.received`、`review.decided`、`release.published`；HMAC 签名、`request_id` 幂等、指数重试（复用 `mp-notify` outbox 与 `0017_developer_webhook_*`） |
| 服务端 IP 白名单 | CIDR 列表 | `client_credentials` 与 `code2session` 来源校验（复用 `0020_bot_ip_allowlist`） |
| 沙箱 / 生产环境 | 两套 `client_secret` 与域名 | 复用 `app_environment`（sandbox / production） |
| 服务端 SDK | `@mp/server-sdk`（Node）、`mp-server-sdk`（Rust / Go 后续）：验 token、调开放 API、验 webhook 签名 | 开发者零协议细节 |

**用户侧"我的授权"**：SDK UI Kit 页面 `mp.auth.openAuthorizations()`，以及宿主外可用的账户 H5 `account.example.com`（soybean blank 布局）。列表显示小程序、scope、授权时间、最近使用；可单项撤销或一键撤销全部；撤销即时生效。

```callout info 与 v0.3 的差别
v0.3 的 code2session 只是"换 openid"；v0.4 把它纳入标准 OAuth 2.0 授权码流程，作为 scope=`openid` 的快捷路径保留。开发者服务器从此通过 token 调用平台开放 API（用户资料、文件、IM、通知），不再自建登录与授权。
```

## W SDK 双能力面：控制台业务开发集中在 SDK

**结论**：开发者平台、租户管理平台、平台运营后台都不再各自手写请求层，而是接入 `mp-sdk` 的 **management（HTTP）面**；运营后台的实时审核窗口可同时接入 **realtime（WSS）面**。业务逻辑（DTO、校验、分页、幂等、刷新、错误映射、权限码）集中在 SDK，三个控制台只剩页面。

**agent-base 里已有的依据**：

| 来源 | 内容 | 本平台处置 |
|---|---|---|
| `docs/agent-base/12-sdk-dual-surface.md` | 一个 SDK 两套能力面：`realtime namespace → WSS`、`management namespace → HTTPS`；三种组合 realtime-only / http-only / combined；每面独立 `CredentialProvider`；关闭一面不影响另一面；不自动跨面降级 | 照搬 |
| `docs/agent-base/29-sdk-host-integration-contract.md` §3 | 模块 `ab-sdk-management`：HTTP Transport、刷新、公开管理 facade，复用 `ApiClient` 与 Web `HttpClientService` | 对应 `mp-sdk-core::management` |
| `detailed-design/sdk/matrix.md` 就绪向量 | 轴 × 面：RT / HT / BO；`RV-MGMT-HT Authenticated / ReauthRequired`，BO 下 Management 与 Account 独立 | 照搬就绪向量与测试格 |
| `crates/uakweb-sdk-core/src/api_client.rs` | `HttpClient` trait、`ApiClient`、`HttpRequest/HttpResponse`、`SimpleHttpClient`（同步 ureq 路径 + 异步路径） | 搬；按 doc 12 §2 修正同步边界，Native 只留异步 |
| `frontend/packages/sdk`（`@vben/sdk`，已实现） | `wasm-adapter.ts`（`WasmSdk`、`WasmAuthManager`）、`services.impl.ts` 约 3600 行：`HttpClientService`（fetch、401 single-flight 刷新 `inflightAuthRefreshPromise`、外部 token getter / refresher 钩子）、`AuthService`、`AdminManagementService`、`AdminBillingService`、`PeerMessagingService`；composables `useSdk / useAuth / useUserInfo / useMenus / useAccessCodes`；同页多实例（按 appId） | fork 为 `sdk/console-sdk`（`@mp/console-sdk`） |
| `frontend/packages/api-client` | BFF 认证 transport（Cookie + CSRF）、PKCE 登录流、`ApiClientError`、`gen:api` 从 OpenAPI 生成类型 | 合并进 `@mp/console-sdk`；`gen:api` 改读本平台 `contracts/catalog.json` |
| `frontend/apps/operations/package.json` | 已同时依赖 `@vben/sdk` 与 `@agent-base/api-client`，即运营后台已是 combined 用法 | 同构 |

```flow LR
[开发者平台 soybean] -> [@mp/console-sdk]: management(dev)
[租户管理平台 soybean] -> [@mp/console-sdk]: management(tenant)
[平台运营后台 soybean] -> [@mp/console-sdk]: management(ops) + realtime(审核实时窗)
[@mp/console-sdk] -> *[mp-sdk-core wasm：management 面]: DTO · 校验 · 分页 · 幂等 · 刷新 · 错误映射
[@mp/console-sdk] --> [mp-sdk-core wasm：realtime 面]: 仅 ops，取证凭据
[mp-sdk-core wasm：management 面] -> [mp-server /api/v1/{dev,tenant,admin}]: Bearer JWT，audience 分面
[mp-sdk-core wasm：realtime 面] --> [mp-server IM 协议服务 :8081]: feature im
[宿主 App mp-sdk] -> [mp-sdk-core native：realtime + media-http]: 不编译 management
[mp-sdk-core native：realtime + media-http] -> [mp-server /oauth2 · /v1/dist · /api/v1/files]
group 控制台构建: @mp/console-sdk, mp-sdk-core wasm：management 面, mp-sdk-core wasm：realtime 面
group 宿主构建: 宿主 App mp-sdk, mp-sdk-core native：realtime + media-http
```

**分层与职责**：

| 层 | 内容 | 语言 / 产物 | 来源 |
|---|---|---|---|
| `mp-sdk-core::management` | `ManagementClient{dev, tenant, ops}` 三个 namespace；每个方法 = catalog 一条 mutation / query；统一 `request_id`、`expected_revision`、`page/page_size`、`RateLimit-*` 退避、`ErrorCode → SdkError` 映射、401 single-flight 刷新、`X-Tenant-Id` 注入 | Rust，feature `management`，wasm 与 native 均可编译 | `api_client.rs` + 设计稿 `ab-sdk-management` |
| 代码生成 | 从 `docs/contracts/catalog.json` + OpenAPI 生成 Rust 方法、serde DTO、TS 类型（`tsify` / `wasm-bindgen`）、权限码常量 | `scripts/gen-sdk.mjs` | agent-base `gen:api`、`product-check.mjs` |
| `@mp/console-sdk` | wasm 加载与多实例；`HttpClientService` 作为 wasm 不可用时的 TS 回退（SSR / 测试）；Vue composables：`useSdk`、`useAuth`、`useMenus`、`useAccessCodes`、`useList(query)`、`useMutation(cmd)`；错误 → 本地化提示 | TS，fork `@vben/sdk` + `api-client` | `frontend/packages/{sdk,api-client}` |
| soybean 适配 | `src/service/request/index.ts` 的 `createFlatRequest` 改为调用 `console-sdk` 的薄适配；`isBackendSuccess / onBackendFail / transform` 全部下沉到 SDK；`hasAuth(code)` 的按钮码来自 `useAccessCodes` | TS | soybean main `packages/axios`、`src/service/request` |
| 页面 | 只保留表单、表格、路由、布局 | Vue | soybean |

**凭据与面的隔离**（照搬 doc 12 §4）：

| 构建 | 编译的面 | 凭据 | 禁止 |
|---|---|---|---|
| 开发者平台 | management(dev) | 开发者 JWT，audience `mp-dev` | 不编译 ops namespace |
| 租户管理平台 | management(tenant) | 租户 JWT，audience `mp-tenant` | 不编译 ops namespace |
| 平台运营后台 | management(ops) + realtime（可选） | 运营 JWT `mp-ops` + 实时窗专用取证会话 | 运营身份不能当 IM 用户会话 |
| 宿主 App | realtime + media-http | 用户设备会话 | 永不编译 management，APK / IPA 不含管理 Secret |
| 开发者服务器 | `@mp/server-sdk` | 客户端凭据 | 不含管理面 |

**combined 的行为**：两面各自初始化、线程与连接；关闭 realtime 只停订阅与本地任务；HTTP 401 不清 WSS 账户，WSS 断线不使 HTTP 失效；同页多环境实例不串 token / baseUrl。

```ts title="@mp/console-sdk · 租户管理平台页面 · sketch"
const sdk = await initConsoleSdk({ surface: 'tenant', baseUrl: API_BASE_URL, credential: bearerFromStore() })
const { items, pagination, refresh } = useList(() => sdk.management.tenant.reviews.list({ state: 'pending', page: 1, page_size: 20 }))
const decide = useMutation((id: string) => sdk.management.tenant.reviews.decide(id, { decision: 'approve', expected_revision: rev }))
// request_id、重试、REVISION_CONFLICT 提示、按钮码校验都在 SDK 内完成
```

| 收益 | 代价 |
|---|---|
| 三个控制台共用一份业务 SDK，接口变更只改 catalog 与生成器 | 控制台首包多一个 wasm（估 1–2 MB，可延迟加载） |
| 契约单源：Rust 服务端、Rust SDK、TS 类型、权限码同一份 catalog 生成 | 生成器是新工程，P1 必须先立 |
| 运营后台能复用 realtime 面做实时审核 / 诊断 | combined 模式需按 doc 12 §7 的验收矩阵测试 |
| 宿主 App 与控制台共享 auth / crypto / file 内核 | wasm 不可用环境（SSR、部分测试）需 TS 回退路径 |

## X 数据模型

```er LR
*tenant
  id uuid PK
  tenant_ref string UK
  state string
  plan_id FK -> tenant_plan
  default_locale string
  custom_domain string
tenant_plan
  id uuid PK
  name string
  review_mode string
  max_miniapps int
  storage_quota_gb int
  search_tier string
  analytics_retention_days int
host_app
  id uuid PK
  tenant_id FK -> tenant
  host_key string UK
  secret_hash string
  platforms string
developer_org
  id uuid PK
  tenant_id FK -> tenant
  org_ref string UK
  owner_user_id bigint
  state string
developer_member
  id uuid PK
  org_id FK -> developer_org
  user_id bigint
  role string
*miniapp
  id uuid PK
  tenant_id FK -> tenant
  org_id FK -> developer_org
  app_id string UK
  state string
  listing string
  capabilities json
  app_secret_hash string
miniapp_i18n
  id uuid PK
  miniapp_id FK -> miniapp
  locale string
  name string
  description text
miniapp_version
  id uuid PK
  miniapp_id FK -> miniapp
  version_name string
  state string
  package_id FK -> package_artifact
  submitted_by bigint
package_artifact
  id uuid PK
  storage_key string
  sha256 string
  size_bytes bigint
  app_config json
review
  id uuid PK
  version_id FK -> miniapp_version
  stage string
  reviewer_id bigint
  decision string
  reason text
release
  id uuid PK
  miniapp_id FK -> miniapp
  version_id FK -> miniapp_version
  slot string
  version_code int UK
  ratio int
miniapp_host_binding
  id uuid PK
  miniapp_id FK -> miniapp
  host_app_id FK -> host_app
  state string
mp_user
  id uuid PK
  tenant_id FK -> tenant
  source string
  host_app_id FK -> host_app
  host_user_id string
  unionid string UK
  locale string
openid_mapping
  id uuid PK
  user_id FK -> mp_user
  miniapp_id FK -> miniapp
  openid string UK
consent
  id uuid PK
  user_id FK -> mp_user
  miniapp_id FK -> miniapp
  scopes json
  granted_at timestamp
  revoked_at timestamp
oauth_client
  id uuid PK
  miniapp_id FK -> miniapp
  environment string
  secret_hash string
  jwks json
  redirect_uris json
  allowed_domains json
  webhook_url string
access_token
  id uuid PK
  token_hash string UK
  user_id FK -> mp_user
  miniapp_id FK -> miniapp
  scopes json
  refresh_family_id uuid
  expires_at timestamp
analytics_outbox
  id bigint PK
  tenant_id FK -> tenant
  event string
  payload json
  flushed_at timestamp
search_outbox
  id bigint PK
  tenant_id FK -> tenant
  index string
  doc_id string
  op string
  generation bigint
tenant 1--* host_app: 拥有
tenant 1--* developer_org: 开通
developer_org 1--* miniapp: 登记
miniapp 1--* miniapp_version: 版本
miniapp_version 1--* review: 两级
miniapp 1--* release: stable/candidate 槽
miniapp *--* host_app: 上架绑定
```

| 表 | PG schema | 单写角色 | 备注 |
|---|---|---|---|
| tenant、users、casbin_rule、menus、files | `public`（沿用 backend 迁移） | `mp_identity_app` | 已有表不改名；`tenant` 加 `plan_id`、`default_locale`、`custom_domain` |
| tenant_plan、tenant_settings、tenant_application、tenant_i18n_override | `mp_saas` | `mp_saas_app` | 套餐与租户设置 |
| host_app、host_app_key | `mp_identity` | `mp_identity_app` | key 的 `secret_hash` argon2 + `sign_key_enc`（HKDF 派生、KMS 加密）用于 HMAC |
| developer_org、developer_member、member_invite | `mp_developer` | `mp_developer_app` | DDL 参考 `0001_core` |
| miniapp、miniapp_i18n、miniapp_version、package_artifact | `mp_miniapp` | `mp_miniapp_app` | `app_config` 存解析后的 `main/app-config.json` |
| review | `mp_review` | `mp_review_app` | `stage = tenant \| platform`；`UNIQUE(version_id, stage)` |
| release、miniapp_host_binding | `mp_release` | `mp_release_app` | `UNIQUE(miniapp_id, slot)`；`version_code` 全局单调序列 |
| host_session、login_code | `mp_dist` | `mp_dist_app` | `login_code` 5 分钟 TTL，可放 Redis |
| mp_user、openid_mapping、consent、oauth_client、authorization_code、access_token、refresh_family、device_key、mfa_challenge、sign_in_throttle、scope_catalog | `mp_auth` | `mp_auth_app` | 表结构搬设计稿 `0017_host_identity_delta`、`0018_console_sign_in`；`account_kind` 枚举加 `user`；token 只存 hash |
| search_outbox、search_index_state | `mp_search` | `mp_search_app` | 索引水位与墓碑 |
| analytics_outbox、analytics_backend_state | `mp_analytics` | `mp_analytics_app` | 只追加 + flush 水位 |
| audit_log | `mp_audit` | `mp_audit_app` | 只追加，`AUDIT_BACKEND` 可换 |
| files、file_quota_usage | `public` / `mp_miniapp` | `mp_miniapp_app` | 沿用 backend `files` 表，加 `app_id` 与 `tenant_id` 谓词 |
| users、tenant_app_id_mappings、chats、dialogs、protocol_messages、pts / qts / seq、auth_refresh_sessions（feature `im`） | `ab_im`（沿用 backend 迁移 `2026-10-27-*_ab_im_*`） | `mp_im_app` | IM 可选模块；`app_id` 映射到 host_app；RLS 同 `ab_im_rls` |

所有含 `tenant_id` 的表自动进入 `rls.sql` 的 `p_tenant_isolation` 策略；不含 `tenant_id` 的表通过父表 FK 做谓词，仓储层测试用 diesel `Instrumentation` 断言每条查询带租户谓词。

## Y 鉴权与会话

| 主体 | 机制 | 会话 | 来源 |
|---|---|---|---|
| 开发者 | 邮箱 + 口令（argon2），JWT access + refresh，`Claims{sub, tenant_id, app_id, device_id, auth_session_id, token_type}`，audience `mp-dev` | access 1h，refresh 7d，刷新会话持久化 | backend `services/auth.rs` |
| 租户管理员 / 审核员 | 同一 AuthService，audience `mp-tenant`，Owner / Admin 强制 TOTP；租户自定义域名下登录 | access 1h，空闲 2h | TOTP 参考 `0019_mfa_challenge` |
| 平台运营 | audience `mp-ops`，强制 TOTP，企业网入口 | access 30 分钟，空闲 30 分钟 | 同上 |
| 宿主 App 服务端 | `X-Host-Key` + HMAC-SHA256(ts + path + body)，5 分钟时间窗 | 无会话 | `hostim-conformance/src/signature.rs` |
| 宿主终端（dimina） | 清单 / 搜索 GET 带 `host`、`device`、`ts`、`sign`；下载走 CDN 签名 URL（10 分钟） | 无 | 新增 |
| 终端用户（SDK） | 设备会话 `device_key` + 平台账号或宿主映射；每小程序一组 `mpat_` / `mprt_` token 族，scope 隔离 | access 15 分钟，refresh 30 天滑动 / 90 天上限 | 设计稿 `security/authn-authz.md`、`0017_host_identity_delta` |
| 开发者服务器 | `client_secret_basic` 或 `private_key_jwt`；`client_credentials` 获取应用级 token | 应用 token 1 小时 | 设计稿 `0018_console_sign_in` |
| 开发者业务后端（兼容路径） | `appId` + `AppSecret` 调 `code2session`，等价 scope=`openid` 授权码换取 | 无 | 新增 |
| 定时任务 / worker | `CRON_AUTH_TOKEN` 注入系统管理员 | — | backend `middleware/auth.rs` |

三个控制台的 token audience 互不通用。权限判定顺序：面匹配 → 租户状态 → 套餐配额 → Casbin `(sub, dom, obj, act)` → 资源归属 → 附加条件（非本人审核、第二审批人）。

## Z 包管理与构建

| 环节 | v1 方案 | 说明 |
|---|---|---|
| 编译 | 开发者本地 `dmcc build -c src -s dist`，`mp-cli upload` 上传编译产物 zip | 与微信开发者工具"上传"同模型；服务端不跑 Node |
| 校验 | 必须有 `main/app-config.json`、`main/logic.js`；解析 `app.pages`、`subPackages`、`tabBar`；zip 内 appId 必须等于路径 appId | 规则来自 `docs/Host-Package-Management.md` |
| 限制 | 按套餐 `max_main_pkg_mb` / `max_total_pkg_mb`；文件数 ≤ 5000；禁止 `..` 路径 | 运营可改 |
| 存储 | `packages/{tenant}/{app}/{version_id}.zip`，`StorageBackend` 本地 / 代理 S3 / 直连 S3；`sha256` 入库；租户配额计数 | `src/storage` |
| 清单生成 | 发布时按 release 槽生成：`appId,name,path,versionCode,versionName,packageUrl,sha256` | dimina 清单优先于 zip 内 `config.json` |
| 分发 | `packageUrl` 为 CDN 签名 URL，10 分钟有效；清单响应 `Cache-Control: no-store` | 灰度按设备分桶 |
| 预置 | 宿主可下载任一已发布包内置到 `assets/jsapp/<appId>/<appId>.zip` | dimina 内置包 `versionCode` 更高才覆盖 |
| v2 可选 | 服务端构建：Node worker 调用 `@dimina/compiler` 的 `build()` | 需隔离沙箱 |

```tree list
上传 zip 根目录 | dimina Host-Package-Management 要求
  main/
    app-config.json | 必需；平台解析 pages / subPackages / tabBar
    logic.js | 必需
    app.css
    pages_index_index.js
    static/
  `sub_<root>/` | 分包，各自 logic.js
  miniprogram_npm/
  config.json | 可选；平台发布时按清单覆盖
```

## P27 前端架构（soybean-admin，四个应用）

| 决策 | 选择 | 理由 |
|---|---|---|
| 分支 | soybean-admin main v2.3.0（D1 冻结） | 稳定；NaiveUI 生态成熟；monorepo 适合多应用；请求层是独立包易替换 |
| 应用数 | `web/apps/{developer,tenant,operations,website}` + `web/packages/{console-sdk-adapter,shared,locales,axios,hooks,…}` | 身份 audience、域名、菜单完全不同；租户平台支持自定义域名与品牌 |
| 共享 | `web/packages/shared`：角色常量、按钮码、OpenAPI 生成的 TS 类型、品牌主题注入；`web/packages/locales` | 从 `docs/contracts/catalog.json` 生成 |
| 请求层 | `src/service/request` 的 `createFlatRequest` 改为薄适配，调用 `@mp/console-sdk` 的 management 面；信封判断、刷新、错误提示、幂等、分页都在 SDK（W 节） | agent-base `frontend/packages/sdk` 同构 |
| 后端地址 | `VITE_SERVICE_BASE_URL` 指向 mp-server；开发期 `VITE_HTTP_PROXY=Y` 代理到 `http://127.0.0.1:8080` | soybean main 已有机制 |
| 信封 | SDK 内按后端整数 `code` 判断；`VITE_SERVICE_SUCCESS_CODE=0` 只用于 TS 回退路径 | 单源在 SDK |
| 退出登录码 | `VITE_SERVICE_LOGOUT_CODES=1102`、`VITE_SERVICE_MODAL_LOGOUT_CODES=1200,1301,1303`、`VITE_SERVICE_EXPIRED_TOKEN_CODES=1101`；1100 不进退出列表（登录表单错误） | 对齐 `error-codes.md` |
| 菜单 | `VITE_AUTH_ROUTE_MODE=dynamic`，菜单树经 `useMenus()` 取自 SDK（底层 `GET /api/v1/menu/user`，适配为 elegant-router 的 `getUserRoutes` 形状） | backend `api/menu` 已有，且与 Casbin 同步；composable 搬 `@vben/sdk` |
| 用户信息 / 按钮码 | `useAuth()` + `useAccessCodes()` 映射为 `AuthUserDTO{roles, buttons, homePath}`；`v-auth` 读 SDK 权限码常量 | backend `api/user.rs`；`@vben/sdk` composables |
| i18n | vue-i18n 11，`zh-CN / en / ja-JP`，租户覆盖词条在登录后合并 | soybean main `src/locales` |
| 租户品牌 | 租户平台启动时读 `GET /api/v1/public/tenant-branding?domain=`，写入 soybean theme store 主题色与 NaiveUI `themeOverrides`、Logo | soybean main theme store |
| 看板图表 | echarts 6（soybean main 已内置 `useEcharts`） | 现成 |
| 生产集群 | 纯静态，Nginx 托管 | 无前端服务进程 |

**开发者平台页面**：工作台、组织、成员、小程序列表、小程序详情（版本、审核、发布、宿主绑定、凭证、Webhook、用量、i18n）、搜索、文档。

**租户管理平台页面**：

- 租户看板、宿主 App、开发者组织（含入驻审批）
- 小程序、审核队列、强制下架、搜索、统计
- 设置（审核模式、语言、品牌、域名）、成员、审计

**平台运营后台页面**：

- 租户、套餐、复核队列、跨租户小程序 / 开发者
- 搜索运维、分析运维、全局看板
- 角色与策略、菜单、i18n、审计、系统监控

## P28 部署与运维

```kv cols=3
mp-server HTTP: 8080（`SERVER_PORT`），角色 api / dev / tenant / ops / worker / im 用 `MP_ROLE` 区分
IM 协议服务: 8081（`PROTOCOL_SERVER_PORT`），仅 feature `im` 且 `MP_ROLE=im` 时监听，WSS wire2
授权中心: 每租户 issuer `https://auth.{tenant}.example.com`，签名密钥在 KMS（ADR-0004），`MP_ROLE=auth` 可独立扩容
PostgreSQL: pgvector/pgvector:pg17，本地 25432
Redis: redis:7，本地 26379；限流、登录 code、清单缓存、集群注册
MinIO: 本地 29000 / 29001，桶 `mp-packages`、`mp-exports`
Typesense: typesense/typesense:27，本地 28108（profile search）
ClickHouse: clickhouse/clickhouse-server:24，本地 28123 / 29009（profile analytics；29000 已被 MinIO 占用）
DuckDB: 进程内，文件 `data/analytics/*.duckdb`
观测: OTel Collector 4317/4318 → Prometheus 29090 · Grafana 23000 · Tempo 23200 · Loki 23100
健康检查: `GET /api/v1/health/live`、`/ready`（DB + 审计 + S3 + 搜索 + 分析）、`GET /metrics`
```

| 项 | 做法 | 来源 |
|---|---|---|
| 本地环境 | `deploy/local/docker-compose.yml` 去掉 scylla 默认，加 `search`、`analytics`、`scylla` 三个 profile；`scripts/local/mp-db.sh up` | 搬 `deploy/local`、`scripts/local/ab-db.sh` |
| 迁移 | `mp-migrate bootstrap-local` → `up` → `roles.sql` → `rls.sql`；`migrations.lock.json` 哈希门禁 | 搬 `tools/ab-migrate`、`crates/infra/migrations` |
| 配置 | `config/{default,development,production,local}.toml` + 环境变量前缀 `APP__`；后端选择 `DATABASE_BACKEND`、`MQ_BACKEND`、`ANALYTICS_BACKEND`、`AUDIT_BACKEND`、`SEARCH_*` | backend `config/mod.rs` |
| 单机部署 | 一个 mp-server + PG + Redis + MinIO + DuckDB + Typesense，适合租户自托管版 | 可插拔后端默认值 |
| 集群部署 | N 个 mp-server + PG 主从 + Redis 集群 + S3 + ClickHouse + Typesense 集群 + NATS；启用 IM 时另加 im 角色实例与推送凭据 | ADR-0001 / 0002 |
| 日志 | JSON 结构化，ADR-0014 脱敏层，`Secret<T>` 类型 | `crates/infra/observability` |
| 镜像 | 多阶段 Dockerfile，rust:1.96 构建，distroless 运行；前端 nginx 镜像 | 参考 `frontend/scripts/deploy/Dockerfile` |
| 备份 | PG 每日全量 + WAL；S3 版本化；搜索与分析库可重建，不单独备份 | ADR-0002 口径 |
| CI | `cargo fmt/clippy/test` + 契约测试（PG17 容器）+ 后端 parity 检查 + 前端 `vp build/typecheck/test` + `product-check` | `.github/workflows/{rust,frontend,dd}.yml` |

## P29 测试与工程规范

| 层 | 内容 | 规范来源 |
|---|---|---|
| L0 单元 | 状态机、version_code 铸造、灰度分桶、包校验、签名、配额、语言协商 | AI-TDD.md，`should_<expected>_when_<condition>` |
| L1 契约 | 每个仓储的 `*_postgres_contract_test.rs`；RLS 未设租户必须拒绝；搜索 / 分析两实现共用契约测试 | backend `tests/` 模式；`storage_parity_contract` |
| L2 集成 | 上传 → 租户审核 → 平台复核 → 发布 → 清单 → 搜索可见 → 事件入库 全链路 | 新增 |
| L3 E2E | Playwright 跑三个控制台；宿主 demo App 拉真实清单 | soybean `test/integration/e2e.test.ts` 模式 |
| SDK 面矩阵 | realtime-only / http-only / combined 三组合在 Native 与 wasm 通过；http-only 无 WS 与 IM Store；combined 停一面另一面继续；audience 交叉凭据拒绝；401 single-flight；同页多环境不串 token | doc 12 §7 验收条目 |
| 门禁 | 变更行覆盖 ≥ 90%，错误路径 100%，日志脱敏断言 | AI-TDD.md |
| 流程 | `feature/` 分支、OpenSpec SDD、BugFixIndex.md | agent-code-platform `CLAUDE.md`、`openspec/` |

## P30 实施路线

```callout warn 已被新计划替代
下面的 P0–P7 是 v0.5 时的路线。2026-10-30 起研发按“基座版 F（约 14 周）+ MVP1–MVP5”推进，对照见 `docs/detailed-design/01-review-and-readiness.md` §8，执行以 `openspec/changes/` 为准。
```

```timeline v
*P0 基座搬迁 · 估 3 周 | 复制 backend → mp-server，IM 加 feature 门，改名，跑通认证 / 租户 / Casbin / 菜单 / 文件 / i18n / 缓存 / 存储测试；fork `@vben/sdk` + `api-client` 为 `@mp/console-sdk`，三个控制台用它完成登录、动态菜单、按钮码；docker-compose 与 mp-migrate 可用
P1 SaaS、开发者域与契约生成器 · 估 3 周 | `contracts/catalog.json` + `scripts/gen-sdk.mjs` 生成 management Rust 方法 / DTO / TS 类型 / 权限码；tenant_plan / 配额 / 租户设置 / 租户申请；developer_org / member / invite / 入驻审批；miniapp 登记与 i18n；包上传与校验；AppSecret
P2 两级审核与发布 · 估 3 周 | 租户审核 + 平台复核 + 抽审；release 双槽、version_code 铸造、灰度分桶；三级上下架；审计
P3 分发与宿主接入 · 估 2–3 周 | /v1/dist 清单与签名；CDN 签名 URL；mp-host-sdk 三端薄封装；宿主 demo App 用 dimina 跑通远程更新
P4 搜索、分析与 SDK 内核 · 估 5 周 | Typesense 索引 worker 与终端搜索；analytics_outbox、恢复 DuckDB / ClickHouse 实现、契约测试、三个看板；fork mp-sdk-core 全部模块并过三端 cargo check；MPFile / MPStore / MPMedia（平台原生压缩）ext 模块；@mp/miniapp-sdk
P5 授权中心与开发者对接 · 估 5 周 | mp-auth：/oauth2 全部端点、PKCE、consent、refresh 族、JWKS 与 KMS、每租户 issuer；SDK UI Kit 登录 / 同意 / 我的授权；账户 H5；开发者平台服务器对接页（域名白名单、客户端凭据、scope、Webhook）；@mp/server-sdk；code2session 兼容；MPRequest 受信请求；Webhook outbox；租户品牌与自定义域名；官网与文档
P6 加固与 Harmony 绑定 · 估 3 周 | 双人审批、TOTP、租户级限流、备份演练、ClickHouse 迁移任务；C ABI → NAPI 壳与 ArkTS 包装
P7 IM 与可选能力 · 估 8–10 周 | 启用 feature `im`：协议服务 8081、`ab_im` 迁移、推送通道、MPIM ext 模块、`/v1/open/im`、租户 IM 配额与审核；`animation` + 贴纸包与 `/v1/open/stickers`；`p2p` 发现 / 直连 / 邮箱同步与设备证书；`e2ee` 取回或重写并走安全评审；`im-group`、`ffmpeg-linked` 按需
```

估时按 2 名后端 + 1 名前端 + 1 名端侧工程师，仅供排期参考。

## P31 决策（已冻结）与风险

全部决策已于 2026-10-29 冻结为下表“采用”列；变更需走 ADR。

| 编号 | 事项 | 采用 | 影响 |
|---|---|---|---|
| D1 | soybean 分支 | main v2.3.0（NaiveUI + elegant-router + monorepo）；不用 v3 beta 与 lite | 前端基座 |
| D2 | 包由开发者本地编译上传，还是平台服务端编译 | v1 本地编译 + mp-cli 上传 | 服务端是否引入 Node 沙箱 |
| D3 | 第一刀整体复制 backend 再拆，还是直接按 crate 新建 | 整体复制，测试跑绿后再拆 | 决定 P0 周期 |
| D4 | DuckDB / ClickHouse 实现从 UakWeb 原仓库取回，还是按 trait 重写 | 先尝试取回；取不到则按 trait 重写，两者都要过同一契约测试 | P4 周期 ±1 周 |
| D5 | 搜索引擎默认 Typesense 还是 Meilisearch | Typesense；单二进制、中文分词、向量混合都现成 | 部署组件 |
| D6 | 租户管理平台与运营后台是否合并为一个应用 | 不合并；审计、域名、品牌、会话策略都不同 | 多一个前端应用 |
| D7 | 是否保留 backend 的 billing 域做租户计费 | v1 删除，代码留在 git 历史 | 商业化时回搬 |
| D8 | 审核模式默认值 | 标准版默认 `tenant_then_platform`，抽审 20% | 平台审核人力 |
| D9 | IM v1 范围 | 只做小程序客服 / 通知会话（单聊 + 系统消息）；群组、媒体消息、已读撤回归企业版 | P7 周期与协议服务复杂度 |
| D10 | Harmony SDK 绑定方案 | 照 `dart_c_abi.rs` 导出 C ABI，自研 NAPI 壳；不等 UniFFI 官方支持 | P6 周期 |
| D11 | 文件能力是否允许开发者自带对象存储 | 不允许，统一平台存储与配额；企业版可配租户自有 S3 桶 | 存储成本归属 |
| D12 | 终端用户账号形态 | 同时支持宿主映射与平台原生账号，由租户在宿主 App 维度二选一；同一租户不混用 | 授权中心与 SDK UI 范围 |
| D13 | 授权码的 PKCE verifier 交给小程序 JS 还是只留 SDK | 交给小程序 JS 随 code 一起发往开发者服务器（标准 PKCE）；SDK 同时保留副本 60 秒防丢 | 安全评审 |
| D14 | 媒体压缩默认实现 | 移动端走平台原生编解码回调（MediaCodec / AVFoundation / AVCodec）；`ffmpeg-linked` 只在桌面或宿主自带 FFmpeg 时启用，避免包体与许可问题 | 包体积与 LGPL 合规 |
| D15 | E2EE 来源 | agent-base S2 已删 `src/e2ee`（依赖 `uk-sdk-crypto` 被 deny），ADR-0012 把 E2EE 延后到 V2；本平台从 UakWeb 原仓库取回或按 MLS 重写，先用于 P2P，再用于 IM | 安全评审与密码学依赖审计 |
| D16 | P2P 信令与 NAT 穿透 | 用 `p2p-iroh`（内置中继与打洞）；局域网用 `discovery`；信令经 IM 协议服务 | 是否自建中继节点 |
| D17 | management 面放 Rust（wasm）还是只做 TS | Rust 为主、catalog 生成；TS `HttpClientService` 只作回退。agent-base 现状是 TS 为主、Rust 为设计稿，本平台反过来，换取 Native 与 Web 单一实现 | 生成器与 wasm 体积 |
| D18 | 控制台凭据形态 | 首版 Bearer JWT（backend 已有）；后续可切 BFF Cookie + CSRF（`api-client` 的 `createHttpAuthTransport` 已支持） | 安全评审 |

| 风险 | 说明 | 缓解 |
|---|---|---|
| soybean 2.x 停止新特性 | 2.3 是 2.x 最后维护版，只收安全修复 | 锁定 2.3.0；控制台业务在 `@mp/console-sdk`，迁 3.x 时只换页面层 |
| DuckDB 多实例 | DuckDB 单写者，N 实例不能共享一个文件 | 单实例或租户自托管才用 DuckDB；集群强制 ClickHouse，`MP_ROLE=worker` 只跑一个 analytics worker |
| 搜索索引与 PG 不一致 | 下架后旧文档仍可搜到 | outbox + generation + 查询时二次校验 `listing` |
| dimina 清单与 ext 能力限制 | 原样 GET、无 header 钩子、iOS / Web 复用旧 URL；清单失败继续跑本地包；ext 处理器无 appId | 清单令牌 `mpmt_`、启动前检查 `launch:check`、启动票据 `mplt_`（R26–R30，已按源码核实） |
| 灰度清单被 CDN 缓存 | 分桶结果因设备而异 | 清单 `no-store`，只有 zip 走 CDN |
| 回滚语义 | dimina 只升不降 | 回滚铸新 `version_code` |
| 两级审核拉长上线周期 | 租户 + 平台串行 | 平台抽审而非全审；SLA 看板 |
| RLS 性能 | 每事务 `set_config` + 策略谓词 | backend 已有同模式；索引 `(tenant_id, …)` 前置 |
| 宿主包体积 | Rust 内核加入宿主 App，估增 5–8 MB | 按 feature 裁剪；不启用 `im` 不链接 im-protocol；首版实测 |
| IM 范围蔓延 | 完整 IM 会带回群组、媒体、审核、推送全部复杂度 | D9 锁定客服 / 通知会话；企业版单独立项 |
| SDK 内核全量迁入 | 15 万行含 p2p、动画、E2EE，三端绑定与 wasm 需全部编译通过 | 全部迁但默认 feature 只开核心；可选模块按 feature 单独 CI job |
| 控制台 wasm 体积与加载 | management 面编进 wasm，首包估增 1–2 MB | 延迟加载、按 surface 拆包；TS 回退路径保证可用 |
| 授权中心成为单点 | 所有小程序登录依赖 `/oauth2` | `MP_ROLE=auth` 独立扩容；token 验证走 JWKS 本地验签与 Redis 缓存 introspect；撤销走永不缓存规则 |
| FFmpeg 许可与体积 | LGPL / GPL 组件与数十 MB 体积 | 默认不链接；移动端用系统编解码；`ffmpeg-linked` 文档标注许可义务 |
| P2P 滥用 | 直连可绕过服务端审核与配额 | peer 证书由授权中心签发并可吊销；同租户同宿主限制；租户可禁用 `p2p` scope |
| E2EE 与平台能力互斥 | E2EE 会话无法审核、搜索、客服接入 | 协议 `encryption_mode` 显式；E2EE 会话禁止机器人与索引；文案按 ADR-0012 约束 |
| agent-code-platform 代码耦合 IM | `main.rs` 884 行混装 IM 与 HTTP | P0 第一周专门做删减，以测试为准 |
