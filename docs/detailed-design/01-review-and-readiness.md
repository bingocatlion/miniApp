# 01 架构与产品文档审查结论与详细设计就绪度

> 审查对象：`docs/mp-platform-架构与产品文档.html` v0.5（2026-10-29）。审查人：架构（本 DD 作者）。

## 1. 结论

> **2026-10-30 设计冻结**：经两轮一致性审计（服务端 / 客户端各一轮）与 dimina 源码核实，契约修订 R1–R49 全部回写，模块文档中已无“待确认 / 待契约 / TBD”。进入研发后，契约变更只能走 ADR（`docs/adr/`），并同步修改 catalog、schema 与生成器。

**可以进入详细设计阶段**，条件是本文件 §3 的决策冻结为默认值、§4 的缺口在 DD 首批文档中补齐。v0.5 在定位、角色、租户模型、生命周期、功能清单、架构、后端选型、协议约定、SDK、授权中心、数据模型、部署、路线上已经完整；缺的是非功能、安全、合规、兼容性与可验收的产品细节，这些正是 DD 的内容。

## 2. 逐项审查

| 维度 | v0.5 状态 | 评价 | DD 补齐位置 |
|---|---|---|---|
| 产品定位与边界 | SaaS、四个面、做 / 不做清单 | ok 完整 | — |
| 角色与权限矩阵 | 16 个角色、13 行资源 × 动作 | ok，缺机器可读 `permissions.json` 与按钮码 | `api/catalog.md` §权限码、`frontend/consoles.md` |
| 套餐与配额 | 13 项配额 | ok，缺超限行为与计量口径 | `nfr/slo-capacity-limits.md` §配额 |
| 多租户与隔离 | 请求 / 事务 / RLS / Casbin / 搜索 / 分析 / 存储 / 缓存八层 | ok | `db/schema.md` §RLS |
| 生命周期与审核 | 两组状态 + 三种审核模式 | ok，缺守卫条件、副作用、并发规则 | `db/state-machines.md` |
| 核心流程 | 两张时序图 | warn 缺失败路径（上传中断、审核超时、发布门禁失败、清单签名失败、token 重放） | `sequences/core-flows.md` |
| 功能清单（三控制台 + 官网） | 表格级 | warn 缺用户故事与验收标准 | `product/user-stories.md` |
| 系统架构与后端 | 模块化单体、可插拔后端 | ok | `services/mp-server.md` |
| 搜索 / i18n / 分析 | 设计到字段级 | ok | `services/mp-search.md`、`mp-analytics.md` |
| 代码搬迁对照 | 目录级 | warn 需逐文件 | `migration/backend-copy-plan.md`、`sdk-fork-plan.md` |
| API 协定 | 信封、分页、幂等、错误码 3000 段 | ok，缺完整接口清单与载荷 | `api/catalog.md` |
| dimina 对接 | 清单、ext 模块、签名 | ok，缺桥消息格式与错误传播 | `sdk/ext-bridge-protocol.md` |
| 全能力 SDK | 模块对照、feature、边界 | ok，缺模块内部结构与线程模型 | `sdk/mp-sdk-core.md` |
| 授权中心 | OAuth 角色、端点、scope、token 规则 | ok，缺 PKCE 细节、同意页状态、撤销链、JWKS 轮换 | `services/mp-auth.md`、`security/authn-authz.md` |
| 双能力面控制台 SDK | 分层、凭据隔离 | ok，缺生成器输入输出规范 | `sdk/console-sdk.md` |
| 数据模型 | ER + 表清单 | warn 缺 DDL、索引、约束、分区 | `db/schema.md` |
| 鉴权与会话 | 主体表 | ok | `security/authn-authz.md` |
| 包管理 | 校验规则、限制、存储、清单 | ok，缺校验算法与静态扫描规则 | `services/mp-miniapp.md` |
| 前端 | 决策表 | warn 缺路由树、页面清单、状态管理 | `frontend/consoles.md` |
| 部署与运维 | 端口、组件、CI | warn 缺拓扑、扩容、备份、告警 | `ops/*` |
| 测试 | 分层表 | warn 缺用例清单与门禁 | `testing/strategy.md` |
| 非功能（SLO / 容量 / 保留期） | 无 | no 缺 | `nfr/slo-capacity-limits.md` |
| 安全威胁模型 | 无 | no 缺 | `security/threat-model.md` |
| 合规与隐私（PII、删除、导出、留存） | 仅日志脱敏 | no 缺 | `security/threat-model.md` §隐私、`nfr` §保留期 |
| 版本与兼容（API major、SDK 窗口、清单 schema、dimina 版本） | 无 | no 缺 | `_conventions/api-conventions.md` §版本 |
| 事件与通知目录 | 分散 | warn | `services/mp-notify.md`、`mp-analytics.md` |

## 3. 决策冻结（DD 采用的默认值）

| 编号 | 决策 | DD 采用 |
|---|---|---|
| D1 | soybean 分支 | **main（v2.3.0）**：NaiveUI 2.45 + elegant-router + pnpm monorepo。v3 beta 不用。前端文档按 v2.3 写 |
| D2 | 包编译 | 开发者本地 `dmcc build`，`mp-cli upload` 上传产物 |
| D3 | 搬迁策略 | 整体复制 `crates/backend` → `mp-server`，feature 门控，测试绿后拆 crate |
| D4 | DuckDB / ClickHouse 实现 | 先取回 UakWeb 原文件；取不到按 trait 重写；共用契约测试 |
| D5 | 搜索引擎 | Typesense 默认 |
| D6 | 租户平台与运营后台 | 两个应用 |
| D7 | billing | v1 不做 |
| D8 | 审核模式默认 | `tenant_then_platform`，抽审 20% |
| D9 | IM v1 | 客服 / 通知会话 |
| D10 | Harmony 绑定 | C ABI → NAPI 自研 |
| D11 | 开发者自带对象存储 | 不允许；企业版租户自有 S3 桶 |
| D12 | 终端用户账号 | 宿主 App 维度二选一：宿主映射或平台原生 |
| D13 | PKCE verifier | 随 code 交给小程序 JS；SDK 留 60 秒副本 |
| D14 | 媒体压缩 | 移动端系统编解码；`ffmpeg-linked` 仅桌面 / 自带 FFmpeg 宿主 |
| D15 | E2EE | 先用于 P2P；来源取回或 MLS 重写；P7 |
| D16 | P2P | `p2p-iroh` |
| D17 | management 面 | Rust 为主，catalog 生成；TS 回退 |
| D18 | 控制台凭据 | Bearer JWT 首版 |

## 4. 本 DD 的假设

- 团队：2 后端 + 1 前端 + 1 端侧；Rust 1.96；Node 22；pnpm 10+。
- 首个生产环境：单区域、单 Kubernetes 集群或 3 台 VM；PostgreSQL 17 主从；对象存储兼容 S3。
- dimina 固定 v1.8.0，JSSDK 1.0.72；清单字段集以 `RemoteUpdateManager.kt:469-497` 为准。
- 所有数值限制（配额、TTL、限流）是默认值，运营后台可改，改动写审计。

## 5. 未解决问题（不阻塞 DD，阻塞对应阶段）

| 问题 | 阻塞阶段 | 责任 |
|---|---|---|
| dimina 三端远程清单请求是否透传自定义 query 参数（签名依赖） | P3 | 端侧，开工第一周读 `RemoteUpdateManager.*` 下载代码并写 fixture |
| UakWeb 原仓库 `duckdb_impl.rs` / `clickhouse_impl.rs` / `src/e2ee` 可取回性 | P4 / P7 | 后端 |
| ClickHouse 托管还是自建 | P4 | 运维 |
| 租户自定义域名的证书自动签发（ACME） | P5 | 运维 |
| iroh 中继是否自建 | P7 | 端侧 |

## 6. 契约修订记录（DD 编写过程中，2026-10-29）

各模块文档编写时发现的契约冲突与缺口，已全部回写到 `_conventions/`、`db/`、`api/`。以下为最终裁定。

| 编号 | 问题 | 裁定 | 落点 |
|---|---|---|---|
| R1 | 中间件顺序：Tenant 在 Auth 前 | Auth → TenantIsolation（参考代码依赖已认证用户） | `api-conventions.md` §1 |
| R2 | Host Key 只存 argon2，无法做 HMAC | 新增 `sign_key_enc`（HKDF + KMS 信封） | `schema.md` §4 |
| R3 | webhook 密钥只存 hash，无法签名 | 改 `webhook_secret_enc`，加 `webhook_disabled_at` 与连续失败计数 | `schema.md` §10 |
| R4 | 授权码重放无法定位 token 族 | `refresh_family.origin_code_id` | `schema.md` §10 |
| R5 | code2session 在分发面却不是宿主调用 | 该路由免 Host 签名，用 AppSecret | `api-conventions.md` §1 |
| R6 | 开放 API 缺 scope 用 400 不当 | 新增 3419 `OAuthInsufficientScope`（403） | `error-codes.md` |
| R7 | `access_token.kind=device` 与 `device_session` 重叠 | 删 `device`；新增 `mp_auth.device_session` 与 `oauth.device.challenge/session` 端点 | `schema.md`、`catalog.md` §7 |
| R8 | SDK 无法拿用户 token 给 `mp.request` | 公开 PKCE 子客户端 `<app_id>.sdk`，`oauth.token.device` | `catalog.md` §7 |
| R9 | 清单无已批准能力，SDK 无法 3004 拦截 | 清单增 `capabilities[]`、`scopes[]` | `catalog.md` §6 |
| R10 | RLS FORCE 阻断迁移回填 | 不用 FORCE，应用角色非属主；豁免表 `db/rls-exempt.json` | `schema.md` §12 |
| R11 | `audit_retention_days`、设备上限无列 | 加入 `tenant_plan`；新增 1206 `DeviceLimitExceeded` | `schema.md` §3、`error-codes.md` |
| R12 | `access_token` 每周约 2e8 行 | 按日分区保留 8 天；P5 压测后定是否移 Redis | `schema.md` §13 |
| R13 | 租户 HMAC 密钥无存储 | `tenants.tenant_key_enc`，永不轮换 | `schema.md` §1 |
| R14 | Casbin domain 用域名文本 | 改租户 UUID，迁移改写 `casbin_rule` | `schema.md` §1 |
| R15 | 缺表：worker_lease、capability_request、alias_history、scan_rule、inbox_item、mail_template、revocation_job、host_app_admin、push_credential、搜索 generation 序列 | 全部补入 | `schema.md` |
| R16 | 缺接口：版本分片上传、宿主 App 解封、auth-policy、推荐位、i18n 覆盖 list、站内信、推送凭据、IM 凭据、admin 用户 / 角色 / 策略 / 菜单具体动作 | 全部补入 | `catalog.md` |
| R17 | 撤回权限 Editor+ 与“提交人或 Admin+”不一致 | 条件：提交人本人或 Admin+ | `catalog.md` §3 |
| R18 | `TenantAuditor+` 未定义 | 定义为全部五个租户角色 | `catalog.md` 头部 |
| R19 | SDK 本地错误无码 | 保留 9000–9099 | `error-codes.md` |
| R20 | 控制台三包互斥需要子 feature | `management-dev/tenant/ops` | `ids-time-config.md` §4 |
| R21 | 不透明 token 前缀不全 | `mpdv_`、`mpac_`、`mpcr_`、`hk_` | `ids-time-config.md` §1 |
| R22 | 架构文档 W / P27 节残留 soybean v3 用语（`factory.ts`、`@ubean/i18n`、`@vean/theme`）与 D1 冲突 | 以 `frontend/consoles.md`（v2.3）为准；架构文档下一版同步 | 架构文档 v0.6 |
| R23 | 退出登录码含 1100 会吞掉登录表单错误 | 退出 1102；1200 / 1301 / 1303 弹窗后退出；刷新 1101 | `frontend/consoles.md` |
| R24 | ClickHouse 端口 29000 与 MinIO 冲突 | 改 29009 | `ops/deployment.md` |
| R25 | ClickHouse 按 (租户, 月) 分区导致分区过多 | 按月分区，`tenant_id` 为排序键首列；DuckDB 单文件 | `services/mp-analytics.md` |

| R26 | dimina 清单 GET 原样请求、无 header 钩子，iOS / Web 复用旧 URL，逐次签名不可行 | URL 内长期清单令牌 `mt=mpmt_…`（30 天、轮换并存 7 天、可吊销、绑定设备）；`ts&sign` 可选 | `api-conventions.md` §1、`catalog.md` §6、`schema.md` §9 |
| R27 | dimina 清单失败时继续运行本地包，单靠清单无法强制下架 | 新增 `dist.launch.check`，宿主启动前必调；`allowed=false` 拒绝启动，必要时 `uninstallMiniProgram` | `catalog.md` §6 |
| R28 | dimina 四端 ext 处理器都拿不到调用方 appId；启动 query 在四端都能到 `getLaunchOptionsSync().query` | 主机制：`launch.check` 返回启动票据 `mplt_`，宿主把它放进启动 query `__mpt`（Android 拼进 `MiniProgram.path`，iOS / Harmony 用 `DMPLaunchConfig.query`，Web 拼进 `openApp` path），JS 壳在每次桥调用的 `data` 里带上，原生端用票据反查 appId。交叉校验：Harmony 按 App 注册闭环取 `app.appConfig.appId`，Android 用 `MiniApp.registerApi(BaseApiHandler)` 的 `appId` 参数，Web 用 `registerApi` 的 `this.appId`；iOS 只用票据（可选向 dimina 提 `public appId` 补丁） | `sdk/ext-bridge-protocol.md` |
| R29 | `extOnBridge` 不传 data、订阅错误不回 JS；`extOffBridge` 带回调会被当成新订阅 | 订阅分两步：先 `extBridge(event:'<x>.watch')` 一次性调用（带票据、能收错误），成功后 `extOnBridge` 只收事件；取消用 `extBridge(event:'<x>.unwatch')`，不用 `extOffBridge` 带回调 | `sdk/ext-bridge-protocol.md` |
| R30 | dimina Web 只读清单 `appId` / `path`，静态文件从 `webBaseUrl` 加载 | Web 宿主清单附 `webBaseUrl`（CDN 签名前缀） | `catalog.md` §6 |

| R31 | `tenants.state` 列缺失；`users.mfa_secret_enc` 缺失 | 补列 | `schema.md` §1 |
| R32 | `authorization_code.redirect_uri`、`scope_catalog.deprecated` 缺失 | 补列；scope 只可 deprecate 不可删，`admin.scopes.deprecate` | `schema.md` §10、`catalog.md` §5 |
| R33 | 缺表 `async_job`、`store_kv`；控制台兜底搜索缺索引 | 补表；`pg_trgm` + `ix_miniapp_name_trgm` | `schema.md` §6、§11 |
| R34 | `mail_template` 主键含可空列 | `tenant_id` 默认 system tenant | `schema.md` §11 |
| R35 | 10 张表既无租户列也未登记豁免，`mp-migrate check` 会失败 | 全局表入 `exempt`；子表 / 可空租户表入 `parent_policy` | `db/rls-exempt.json` |
| R36 | 前缀与 HMAC 域分隔未定义 | `mps_`、`mphu_`、`whsec_`、`mp_ses_`；`"dev\0"` / `"oid\0"` / `"uid\0"` | `ids-time-config.md` §1 |
| R37 | 每 Host Key 清单 600 rpm 与容量模型冲突 | 每令牌 60、每 IP 1200、每宿主 ≥ 20000 rpm；`launch.check` 每设备 30 rpm | `api-conventions.md` §5 |
| R38 | 清单令牌错误混用 3400 | 新增 3404 `ManifestTokenInvalid` | `error-codes.md` |
| R39 | `oauth.authorize` 缺 `login_required`；`dist.events.batch` 缺去重键 | 补 `status:'login_required'`、`event_id?` | `catalog.md` §6、§7 |
| R40 | 跨租户立即吊销 Host Key 无接口；租户注销无申请接口 | `admin.host_apps.keys.revoke`、`tenant.tombstone.request` | `catalog.md` §4、§5、`state-machines.md` §5 |
| R41 | 平台复核阶段不可撤回 | `:withdraw` 对 `tenant_review` / `platform_review` 都可用 | `state-machines.md` §1 |
| R42 | 开发者面按钮码不分组织 | `auth.user_info.orgs[].my_role`，按组织再过滤 | `catalog.md` §2 |
| R43 | SDK 能力集、域名白名单、规范 appId 来源分散 | `dist.launch.check` 返回 `app_id`、`path`、`capabilities[]`、`scopes[]`、`allowed_domains`，为唯一权威来源；SDK 不自取清单 | `catalog.md` §6 |
| R44 | `oauth.device.challenge` 入参与模块不一致 | `{device_key_ref}` | `catalog.md` §7 |
| R45 | 租户覆盖词条只有 Admin 可读；宿主管理员看不到宿主列表；审核员看不到模板 | `i18n_overrides.list` → TenantAuditor+；`host_apps.list/get` → TenantHostAdmin+（限名下）；`review_templates.list/get` → 审核员 | `catalog.md` §4、`permissions.json` |
| R46 | 运营实时窗无凭据签发 | `admin.realtime.credentials.issue`（P7，第二审批） | `catalog.md` §5 |
| R47 | catalog 行用 `/`、`/ \`x\``、`.*` 简写，生成器有二义 | 全部展开为显式方法 ID（262 个）；校验脚本确认其余文档引用的方法 ID 全部存在 | `catalog.md` |
| R48 | `permissions.json` 与 catalog 漂移 | 重建并校验：dev / tenant 120 个方法与 catalog 一一对应 | `product/user-stories.md` |
| R49 | dimina 安装 / 卸载 / 启动签名未固定 | Android `Dimina.uninstallMiniProgram(appId, clearUserData, completion)` 等已按源码钉死；Harmony 卸载并发会抛错，SDK 串行化 | `sdk/bindings.md` |

## 7. 实现阶段任务（不涉及设计变更）

以下各项的设计决定已定，只是需要在对应阶段的实现中完成或验证。

| 项 | 阶段 | 做法 |
|---|---|---|
| `animation`（rlottie）与 `e2ee` 上游因加密权利被删 | P7 | 设计已定：首版只承诺 Lottie / APNG；rlottie 与 E2EE 取回或按 MLS 重写（D15），接口不变 |
| 参考 SDK 用全局 `RUNTIME` 与 `block_on`、`api_client.rs` 有同步 ureq 路径 | P4 | 改为每实例 runtime + 纯异步，CI grep 禁 `block_on` |
| p2p 迁移删除后后续 im 迁移是否引用 p2p 表 | P0 | `migration/backend-copy-plan.md` 中 grep 步骤 |
| `sequences/core-flows.md` 的 11 张 Mermaid 图只做了脚本级语法检查，未渲染 | P0 | CI 加 `mmdc` 渲染校验（不影响设计内容） |

## 8. 阶段命名对照（2026-10-30）

研发计划已改为“基座版 F + MVP1–MVP5”。四个前端（官网、开发者后台、租户管理后台、平台管理后台）各 MVP 的页面任务已提前建成 OpenSpec change（用户 2026-11-02 要求），页面级计划见 `docs/product/frontend-dev-plan.md`；它们依赖的后端方法仍在 F 完成后随各 MVP 后端 change 创建。DD 与架构文档中出现的 P0–P7 按下表对应；`testing/strategy.md` §11 的 P0–P7 验收清单按此表归入新阶段。

| 新阶段 | 包含旧阶段内容 | OpenSpec |
|---|---|---|
| F 基座版（约 14 周） | P0 全部；P4 的 SDK 内核 fork 与绑定；P5 的身份底层件（Host Key、设备会话、mp_user）；P6 的 Harmony 绑定；P7 的 IM 与 P2P 运行态、动画迁移；P3 的清单令牌与 launch:check 服务端 | `openspec/changes/f1-…` 至 `f8-…` |
| MVP1 上架主链路 | P1 的小程序登记与包校验；P2 的单级审核与发布；P3 的宿主接入业务部分 | 前端：`openspec/changes/mvp1-web-pages`（2026-11-02 已创建）；后端：F 完成后创建 |
| MVP2 SaaS 运营 | P1 的套餐配额与开发者入驻；P2 的两级审核与审计；P4 的搜索与看板 | 前端：`mvp2-web-pages`；后端：F 完成后创建 |
| MVP3 开放能力 | P4 的 MPFile / MPStore / MPMedia；P5 的授权中心业务、开发者对接、Webhook | 前端：`mvp3-web-pages`；后端：F 完成后创建 |
| MVP4 规模与加固 | P6 除 Harmony 外的全部 | 前端：`mvp4-web-hardening`；后端：F 完成后创建 |
| MVP5 IM 产品化与高级能力 | P7 的产品化部分（客服会话、审核、配额、动画运行态、E2EE、群组） | 前端：`mvp5-web-im`；后端：F 完成后创建 |
