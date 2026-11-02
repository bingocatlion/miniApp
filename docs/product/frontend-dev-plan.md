# 前端页面开发计划（官网 / 开发者后台 / 租户管理后台 / 平台管理后台）

- 日期：2026-11-02
- 状态：草案，待评审
- 输入：
  - 四份原型 `docs/product/prototypes/{website,developer,tenant,operations}/`，以及各自 README 的缺口与冲突清单；
  - `docs/detailed-design/frontend/consoles.md` §6–§11；
  - `docs/contracts/catalog.json`、`docs/product/permissions.json`；
  - `docs/detailed-design/01-review-and-readiness.md` §8（F + MVP1–MVP5 阶段对照）。
- 与 OpenSpec 的关系（2026-11-02 更新）：
  - 本文的页面任务已拆进五个 OpenSpec change：`mvp1-web-pages`、`mvp2-web-pages`、`mvp3-web-pages`、`mvp4-web-hardening`、`mvp5-web-im`（`openspec/changes/`）。
  - 它们共享四个 capability：`console/website`、`console/developer-console`、`console/tenant-console`、`console/ops-console`，后一个 MVP 在前一个的基础上追加要求。
  - 后端方法不在这些 change 里。各 MVP 的后端 change 仍在 F 完成后创建，前端 change 的任务逐条标出依赖的方法。
  - 本文与 change 不一致时，以 change 为准，并回改本文。

## 1. 范围与前提

| 应用 | soybean 工作区包 | 原型 | 底座（F 期） |
|---|---|---|---|
| 官网 `website` | `apps/website` + VitePress 文档站 | `prototypes/website/`（10 页） | f8 任务 1.4、9.4：空页面、公告、语言 |
| 开发者后台 `developer` | `apps/developer` | `prototypes/developer/`（30 页） | f8：登录、MFA、动态菜单、按钮码、i18n、品牌 |
| 租户管理后台 `tenant` | `apps/tenant` | `prototypes/tenant/`（24 页） | f8：同上，外加租户品牌注入（consoles §10）和自定义域名 |
| 平台管理后台 `operations` | `apps/operations` | `prototypes/operations/`（25 页） | f8：同上，外加租户切换器 |

前提条件：
1. **f8-console-foundation 已完成。** 本文的所有页面任务都建立在 f8 的 console-sdk、登录与 MFA、`auth.menu` 动态菜单、`hasAuth` 按钮码、i18n、错误码映射和 E2E 框架之上，不重复底座工作。
2. **后端方法先于页面。** 每个页面任务列出所依赖的 catalog 方法。方法所在的 MVP 后端任务没有完成时，页面只能对 mock 开发，不能验收。
3. **原型只作交互参考。** 原型里的「原型控制」条、状态切换面板和黄色「待确认」框，实现时一律删除。视觉以正式设计稿为准，原型的配色和插画都是占位。

### 1.1 租户管理后台（2026-11-02 用户决定）

**MVP1 的单级审核由租户承担。** 平台复核属于两级审核，放到 MVP2。

- MVP1 的上架主链路：开发者提审 → 租户审核 → 发布到已批准绑定的宿主。租户侧的审核、宿主登记、Host Key 和上架绑定审批都在租户管理后台（`apps/tenant`，`/api/v1/tenant`，aud `mp-tenant`）上完成。
- 租户管理后台是独立应用，不与开发者后台或平台管理后台合并（consoles §1：四个 app 互不引用，CI 阻断相互 import）。审核工作台是 `packages/shared` 里的公共组件：租户版做单级审核，运营版加 `stage=platform` 做复核。
- MVP1 的审核模式取 `tenant_only`（mp-review §1：`review_mode_override` 或套餐 `review_mode`）。MVP2 才启用 `tenant_then_platform`。
- §3 的租户页面任务按 consoles §6.2、catalog 的 `tenant.*` 方法和原型 `prototypes/tenant/` 编写，缺口见 §5（`T-` 前缀）。

## 2. 阶段总览

| 阶段 | 官网 | 开发者后台 | 租户管理后台 | 平台管理后台 |
|---|---|---|---|---|
| F（f8） | 骨架：首页、套餐静态页、公告、404、语言 | 登录、MFA、菜单、403/404/500 骨架 | 登录、MFA、菜单、品牌注入骨架 | 登录、MFA、菜单、租户切换器骨架 |
| MVP1 上架主链路 | — | 账号与组织、小程序登记、版本上传、提审、发布、宿主绑定 | 宿主与 Host Key、上架绑定审批、开发者组织审批、审核队列与工作台、审核模板、小程序管控、成员、基础设置 | 小程序管理、运营账号与权限 |
| MVP2 SaaS 运营 | 租户申请、套餐内容、公告内容 | 用量与配额、搜索、统计、多语言 | 看板、组织详情、用量、搜索、统计、审计、品牌与域名、多语言覆盖、通知、推荐位、注销申请 | 平台复核工作台、租户、入驻申请、套餐、开发者组织、双人审批、审计、搜索与分析运维、系统设置 |
| MVP3 开放能力 | 文档中心、我的授权 H5 | 服务器对接（OAuth 客户端、scope、Webhook）、授权用户、文件 | 能力申请裁决、认证策略、终端用户与授权撤销 | 授权中心：scope 与签名密钥 |
| MVP4 规模与加固 | 合规页（隐私政策、服务条款） | 高危动作的禁用与 step-up 全覆盖 | 同左；自定义域名下的登录与品牌 | 高危清单与双人审批对齐、紧急开关、限流可视化 |
| MVP5 IM | — | 客服会话、配额（另行规划） | 宿主推送凭据 | 实时凭据签发、IM 审核（另行规划） |

每个 MVP 内部都按三个阶段推进，每个阶段的产出都能独立验收：
1. **契约裁决**：关闭第 5 节中属于该 MVP 的缺口，更新 catalog 和 permissions.json，并重新生成 console-sdk。
2. **页面实现**：按第 3 节的任务逐页实现，对接真实后端方法。
3. **验收**：第 4 节的 E2E、角色矩阵和状态覆盖全部通过。

## 3. 页面任务

记法说明：
- 页面名用原型的文件名（不含 `.html`）。
- 「方法」列只列主要的 catalog 方法。
- 「缺口」列引用第 5 节的编号。

### 3.1 MVP1 上架主链路

**开发者后台**

| 编号 | 页面 | 内容 | 方法 | 缺口 |
|---|---|---|---|---|
| D1.1 | `login-pwd`、`login-register`、`login-reset-pwd`、`login-verify-email`、`login-totp` | 登录、注册、找回密码、邮箱验证、MFA（在 f8 登录骨架上补业务字段） | `auth.login`、`auth.register`、`auth.password.reset`、`auth.verify_email`、`auth.mfa.*` | D-09、D-13、D-21、D-22 |
| D1.2 | `invites-accept` | 接受组织邀请 | `dev.invites.accept` | — |
| D1.3 | `home` | 工作台：我的组织、最近版本、待办；`orgs[]` 为空时引导创建组织 | `dev.orgs.list`、`dev.apps.list` | D-12 |
| D1.4 | `orgs`、`orgs-detail`（资料、成员、邀请页签） | 组织的创建、资料、成员与角色、邀请 | `dev.orgs.*`、`dev.members.*` | D-06、D-07、D-20 |
| D1.5 | `apps`、`apps-create`、`apps-detail-overview` | 小程序列表、登记、概览 | `dev.apps.*` | D-02、D-22 |
| D1.6 | `versions-upload` | 分片上传、包预检、上传进度 | `dev.versions.upload_sessions.*`、`dev.versions.upload` | D-05、D-16 |
| D1.7 | `apps-detail-versions`、`versions-detail` | 版本列表、状态机、提审、撤回、下载 | `dev.versions.*` | D-05、D-17、D-18 |
| D1.8 | `apps-detail-reviews` | 审核记录与结论 | `dev.reviews.get` | D-14 |
| D1.9 | `apps-detail-releases` | 发布、灰度、回滚 | `dev.releases.*` | D-04、D-15 |
| D1.10 | `apps-detail-host-bindings` | 申请绑定宿主、查看状态 | `dev.apps.host_bindings.*` | D-08 |
| D1.11 | `account`、`403`、`404`、`500` | 账号资料、MFA 管理；错误页 | `auth.user_info`、`auth.mfa.*` | D-10 |

**租户管理后台**

| 编号 | 页面（consoles §6.2 key） | 内容 | 方法 | 缺口 |
|---|---|---|---|---|
| T1.1 | `login`（pwd-login / reset-pwd / totp） | 登录，Logo 与主色按租户注入 | `auth.login`、`auth.mfa.*`、`public.tenant_branding.get` | T-44、T-45、T-46、T-47、T-51 |
| T1.2 | `home`（基础版） | 待办：待审核、待批绑定、待批组织 | `tenant.reviews.list`、`tenant.host_bindings.list`、`tenant.developer_orgs.list` | T-29、T-48 |
| T1.3 | `host-apps`、`host-apps_detail`（资料、Host Key、上架绑定页签） | 宿主 App 登记、停用；Host Key 签发、轮换（7 天过渡）、吊销，secret 一次展示 | `tenant.host_apps.*`、`tenant.host_apps.keys.*` | T-12、T-13、T-14、T-15、T-16、T-49 |
| T1.4 | `host-bindings` | 待批准的上架绑定队列，批准或驳回（带原因） | `tenant.host_bindings.list/decide` | T-18 |
| T1.5 | `developer-orgs` | 开发者组织入驻审批、封禁、解封 | `tenant.developer_orgs.list/approve/suspend/unsuspend` | T-20、T-55 |
| T1.6 | `reviews`、`reviews_detail` | 审核队列（领取、释放、自审拦截 3202）和工作台（包信息、校验报告、能力差异、历史、checklist、裁决 3201/3204/3901）；与运营版共用组件 | `tenant.reviews.*` | T-01、T-02、T-03、T-04、T-05、T-06、T-07、T-08、T-10、T-11、T-50 |
| T1.7 | `review-templates` | 审核模板 CRUD、默认模板 | `tenant.review_templates.*` | T-52 |
| T1.8 | `apps`、`apps_detail`（版本、发布页签） | 本租户小程序；强制下架、恢复、封禁、解封 | `tenant.apps.list/get/force_offline/restore/suspend/unsuspend` | T-21、T-54 |
| T1.9 | `members` | 租户成员加入、改角色、移除 | `tenant.members.*` | T-14、T-42 |
| T1.10 | `settings`（general、review-mode 页签） | 基本信息；审核模式（MVP1 固定 `tenant_only`，只读展示） | `tenant.settings.get/update` | T-01、T-33 |

**平台管理后台**

| 编号 | 页面 | 内容 | 方法 | 缺口 |
|---|---|---|---|---|
| O1.1 | `login` | 口令加 TOTP 登录，首次登记 TOTP | `auth.login`、`auth.mfa.*` | O-G08、O-G12 |
| O1.2 | `home` | 待办卡片（待复核、待审批），按角色门控 | 各列表的 `total` | O-G07 |
| O1.3 | `apps` | 全平台小程序、强制下架、封禁 | `admin.apps.*` | O-C02、O-C08、O-C09、O-G04、O-G24 |
| O1.5 | `approvals`（最小版） | 待第二审批列表、批准、驳回；本人发起的行禁用 | `admin.approvals.*` | MVP1-A |
| O1.4 | `users`、`access_roles`、`access_menus`、`access_policies` | 运营账号、角色、菜单、Casbin 策略 | `admin.users.*`、`admin.roles.*`、`admin.menus.*`、`admin.policies.*` | O-C14、O-C22、O-C24、O-G19、O-G22 |

### 3.2 MVP2 SaaS 运营

**官网**

| 编号 | 页面 | 内容 | 方法 | 缺口 |
|---|---|---|---|---|
| W2.1 | `apply` | 租户入驻申请：表单、验证码、限流提示、结果页 | `public.tenant_applications.create` | W-01、W-02、W-03、W-18、W-19 |
| W2.2 | `pricing` | 套餐对比（从静态数据改为运营可维护的数据，见 W-04） | 待定 | W-04、W-05 |
| W2.3 | `home`、`announcements` | 首页内容、公告列表与正文 | `public.announcements.list`、`public.locales.get` | W-06、W-12、W-14、W-15、W-16 |

**开发者后台**

| 编号 | 页面 | 内容 | 方法 | 缺口 |
|---|---|---|---|---|
| D2.1 | `orgs-detail`（用量页签） | 配额与用量 | `dev.usage.get` | D-11 |
| D2.2 | `search` | 全局搜索 | `dev.search` | — |
| D2.3 | `apps-detail-analytics` | 启动与留存统计 | `dev.analytics.query` | D-08 |
| D2.4 | `apps-detail-i18n` | 小程序多语言 | `dev.apps.i18n.*` | D-19 |
| D2.5 | 全局 | 站内信抽屉 | `dev.inbox.*` | O-C10 |
| D2.6 | `orgs`、`home` | 自助入驻：入驻进度、批准或驳回通知、驳回原因与重新创建引导；`tenant_ref` 取当前账号所属租户 | `dev.orgs.*` | T-20、D-07 |

**租户管理后台**

| 编号 | 页面 | 内容 | 方法 | 缺口 |
|---|---|---|---|---|
| T2.1 | `home`（完整版） | 租户看板（consoles §7.5）：图表与下钻 | `tenant.dashboard.get` | T-28、T-29 |
| T2.2 | `developer-orgs_detail` | 组织资料、成员、小程序、用量 | `tenant.developer_orgs.get` | T-19 |
| T2.3 | `usage` | 配额用量 | `tenant.usage.get` | T-29、T-43 |
| T2.4 | `search`、`analytics`、`audit` | 租户内检索；统计（按宿主、小程序下钻，导出 CSV）；审计列表与导出 | `tenant.search`、`tenant.analytics.*`、`tenant.audit.*` | T-24、T-25、T-26、T-27、T-28 |
| T2.5 | `settings`（review-mode、locales、branding、domains、i18n、notify 页签） | 审核模式切到 `tenant_then_platform`；语言；品牌；自定义域名（仅 Owner）；文案覆盖；通知 | `tenant.settings.*`、`tenant.domains.*`、`tenant.i18n_overrides.*` | T-30、T-31、T-34、T-35、T-37、T-39、T-53 |
| T2.6 | `featured` | 推荐位排序（可按宿主限定） | `tenant.featured.list/set` | T-40、T-41 |
| T2.7 | 全局 | 站内信抽屉 | `tenant.inbox.*` | — |
| T2.9 | `settings`、`developer-orgs` | 组织入驻自动审批开关 | `tenant.settings.update` | T-20 |
| T2.8 | 待定 | 租户注销申请（`tenant.tombstone.request`，§6.2 没有页面入口） | `tenant.tombstone.request` | T-38 |

**平台管理后台**

| 编号 | 页面 | 内容 | 方法 | 缺口 |
|---|---|---|---|---|
| O2.0 | `reviews`、`reviews_detail` | 平台复核工作台（两级审核的第二级）：队列、领取、checklist、裁决 | `admin.reviews.*` | O-G01、O-G02、O-C17 |
| O2.1 | `tenants`、`tenants_detail` | 租户列表与详情，封禁、解封、tombstone、套餐设置 | `admin.tenants.*` | O-C01、O-C05、O-G03、O-G05 |
| O2.2 | `tenant-applications` | 入驻申请审批 | `admin.tenant_applications.*` | O-C21 |
| O2.3 | `plans` | 套餐与配额 | `admin.plans.*` | O-C12、O-G20、O-G23 |
| O2.4 | `developer-orgs` | 跨租户开发者组织、封禁 | `admin.developer_orgs.*` | O-G25 |
| O2.5 | `approvals` | 双人审批完整版（在 MVP1 最小版上补过滤、详情、顶栏徽标、过期） | `admin.approvals.*` | O-C04、O-C06、O-C07、O-G11 |
| O2.6 | `audit` | 审计日志 | `admin.audit.list` | O-G17 |
| O2.7 | `analytics`、`analytics-ops`、`search-ops` | 平台统计；分析与搜索后端运维 | `admin.analytics.*`、`admin.search.*` | O-C03、O-C20、O-G09、O-G28、O-G29 |
| O2.8 | `domains` | 自定义域名审核 | `admin.domains.*` | O-G15 |
| O2.9 | `i18n`、`notify-templates` | 平台文案与通知模板 | `admin.i18n.*`、`admin.notifications.templates.*` | O-G10、O-G31、O-G32 |
| O2.10 | `system` | 平台设置（含公告维护） | `admin.system.*` | O-G26、O-G27 |
| O2.11 | 全局 | 站内信抽屉 | `admin.inbox.*` | O-C10 |

### 3.3 MVP3 开放能力

**官网**

| 编号 | 页面 | 内容 | 方法 | 缺口 |
|---|---|---|---|---|
| W3.1 | `docs`、`docs-page` | VitePress 文档站：宿主接入、小程序开发、CLI、API、审核规范；SDK 下载区 | — | W-13 |
| W3.2 | `account-authorizations` | 宿主 WebView 内的「我的授权」H5 | `open.users.me`、`open.authorizations.*` | W-08、W-10、W-11 |
| W3.3 | `consent`（参考稿） | 不是官网页面。交给 SDK UI Kit 的原生同意页实现 | `oauth.authorize*` | W-09 |

**开发者后台**

| 编号 | 页面 | 内容 | 方法 | 缺口 |
|---|---|---|---|---|
| D3.1 | `apps-detail-credentials` | OAuth 客户端、密钥轮换与一次性展示、scope 申请 | `dev.oauth_client.*`、`dev.apps.capabilities.request` | D-02、D-03 |
| D3.2 | `apps-detail-webhooks` | Webhook 配置、测试、投递记录与重投 | `dev.oauth_client.webhook.*`、`dev.webhooks.deliveries.*` | D-03 |
| D3.3 | `apps-detail-authorizations` | 授权用户列表与统计 | `dev.authorizations.*` | — |
| D3.4 | `apps-detail-files` | MPFile 文件管理 | `dev.files.*` | — |
| D3.5 | `docs` | 跳转官网文档站 | — | W-13 |

**租户管理后台**

| 编号 | 页面 | 内容 | 方法 | 缺口 |
|---|---|---|---|---|
| T3.1 | `apps_detail`（能力申请页签） | 开发者能力 / scope 申请的裁决 | `tenant.apps.capabilities.decide` | T-09、T-22 |
| T3.2 | `settings`（auth-policy 页签） | 禁用 scope、强制 MFA 角色、用户来源默认值 | `tenant.auth_policy.get/update` | T-32、T-36 |
| T3.3 | `users`、`users_detail` | 终端用户封禁、解封；授权记录与撤销 | `tenant.users.*` | T-23 |

**平台管理后台**

| 编号 | 页面 | 内容 | 方法 | 缺口 |
|---|---|---|---|---|
| O3.1 | `oauth_scopes` | scope 目录、弃用 | `admin.scopes.*` | O-G14、O-G30 |
| O3.2 | `oauth_keys` | 签名密钥轮换与紧急轮换 | `admin.signing_keys.*` | O-C23、O-G14、O-G18 |

### 3.4 MVP4 规模与加固

| 编号 | 应用 | 内容 | 缺口 |
|---|---|---|---|
| H4.1 | 四个前端 | 「禁用不隐藏」的高危按钮、MFA step-up、1005 限流倒计时、离线横幅，在全部写操作上覆盖并加 E2E | D-04 |
| H4.2 | 平台管理后台 | 第二审批清单与 permissions.json 对齐；`kill.*` 紧急开关；审批人规则 | O-C04、O-C06、O-G27 |
| H4.3 | 官网 | 隐私政策、服务条款页及申请表单的同意勾选 | W-17 |
| H4.4 | 租户管理后台 | 自定义域名下的登录、品牌注入与 Cookie 隔离的 E2E | — |
| H4.5 | 租户管理后台 | 宿主推送凭据页签（feature im，归 MVP5） | T-17 |

## 4. 每个阶段的验收

1. **E2E**：每个页面任务至少覆盖一条主路径，以及该页 §11 中涉及的状态：loading、empty、error 可重试、403、3901、1005、offline。
2. **角色矩阵**：按 permissions.json 计算每个角色的 `buttons[]`。用参数化 E2E 验证三件事：菜单可见性、按钮是隐藏还是禁用、直接访问 URL 时返回 403。
3. **路由与方法一致性**：CI `check-route-methods` 通过，即每个 `admin.*` / `dev.*` 写方法都有页面入口。原型已发现的例外是 O-G04。
4. **i18n**：三种语言的 key 都齐全；页面正文不能硬编码中文。原型只翻译了菜单和顶栏，正文是本阶段的新工作。
5. **品牌**：对外名称一律为 Owl，不出现 `MP` 字样（W-15）。

## 5. 缺口与冲突（按阶段归属）

以下编号沿用各原型 README 的编号，前缀表示来源：
- `W-`：官网 README §4；
- `D-`：开发者后台 README §6；
- `O-C`、`O-G`：平台管理后台 README §7 的冲突与缺口；
- `T-`：租户管理后台 README §7 的 T-01 到 T-54；T-55 是编写本计划时补充的。

**每个 MVP 的第 1 阶段必须先关闭本 MVP 的条目。**

### 5.1 MVP1 开工前必须裁决

| 编号 | 问题 | 建议裁决方向 |
|---|---|---|
| T-01 | **最高优先级。** 默认套餐的审核模式是 `tenant_then_platform`（抽审 20%）或 `platform_only`，版本会进入 `platform_review`，而 MVP1 没有平台复核页面，版本会滞留 | MVP1 种子套餐 `review_mode = tenant_only`、抽审比例 0；设置页只读展示审核模式，隐藏含平台审核的选项和「已转平台复核」提示 |
| T-02 | 3202 自审拦截在租户面不可能触发：提交人是 developer 账号，审核员是 tenant_staff 账号 | 改为按「审核员是否同时是该开发者组织成员」判定（按邮箱或身份关联），否则删掉该规则 |
| T-03、T-04、T-05、T-06 | 驳回原因长度（5 还是 10 字）；队列默认排序；切换模板与提审时的 checklist 快照以谁为准；checklist 项类型 | 以 mp-review 为准；工作台以快照为准，不提供切换 |
| T-07、T-08、T-50 | `tenant.reviews.get` 响应形状；审核员不能下载或预览包；租户能否看到平台复核结论 | 补响应结构和 `tenant.versions.download`；租户只看 `stage=tenant` |
| T-10、T-11 | 审核到期的语义；「他人已领取」与权限拒绝同码 1103 | 到期只标记、不改状态；补专用错误码 |
| T-12、T-13、T-14、T-15、T-16、T-49 | Host Key 吊销执行者；签发载荷与 environment；TenantHostAdmin 范围无维护 API；update 是否带 revision；暂停原因；轮换端点写法 | 以 catalog 为准修正架构文档；补 `host_app_admin` 维护方法 |
| T-18 | 已批准的宿主绑定无法由租户撤销 | 补 `tenant.host_bindings.revoke` |
| T-20、T-55 | 组织入驻驳回没有独立方法，自动审批放在不相干的字段里；开发者入驻属于 MVP2，但 MVP1 的开发者必须先挂到租户下 | `approve{decision, reason?}` 写进 catalog；MVP1 由租户手工审批，自助入驻留到 MVP2 |
| T-21、T-54 | 小程序详情的版本、发布页签没有读取方法；恢复 `platform_offline` 返回 1103 还是 3103 | 补读取方法；按 state-machines 返回 3103 |
| T-29、T-48 | 首页待办没有聚合读方法；HostAdmin / Auditor 能看到待审卡片却进不了审核页 | MVP1 用各列表的 total；卡片按路由角色门控 |
| T-33、T-42 | 设置的 general 页签内容未定义；成员加入载荷、邀请、Owner 转让 | 定义 general 字段；`members.add` 走邮箱邀请 |
| T-44、T-45、T-46、T-47、T-51 | 首次 TOTP 登记、接受邀请没有路由；pending 租户的 1303 与激活流程冲突；TOTP 错码；`VITE_APP_TITLE` 改为 Owl；共享域名下登录如何确定租户 | 补 `invites-accept` 和 TOTP 登记路由；激活流程豁免 1303；共享域名登录先选租户 |
| T-52 | 审核模板载荷：默认模板、删除、`stage`、平台模板 | 补载荷定义 |
| D-05 | 上传后的初始状态有 `validating`、`dev`、`uploaded` 三种写法 | 统一为 catalog 的 `validating`，并修正架构 G、H 节 |
| D-04、O-C08 | 发布按钮在 Editor 下是隐藏还是禁用；Security 的高危动作是否也需要双人审批 | 发布按钮按 §5.2 隐藏，并修正 AC-REL-10；高危动作一律双人审批 |
| D-06 | 缺少邀请列表与撤销方法 | 补 `dev.invites.list` / `revoke` |
| D-07、D-08 | 创建组织时 `tenant_ref`、绑定宿主时 `host_ref` 没有来源 | D-07：按 mp-developer §5 取当前账号所属租户；D-08：补 `dev.hosts.options` |
| D-09、D-13 | `auth.password.reset` 载荷未定义；`verify-email` 路由形态不一致 | 定义载荷；统一为 `login` 的子模块 |
| D-14 | 审核「补充材料」没有方法 | 在 MVP1 内补方法，或从架构 I 节删除 |
| D-15 | 灰度比例的取值范围 | 定为 1–100 的整数；0 视为未发布 |
| D-16、D-17、D-18 | 上传会话权限漏项、下载门控、撤回所需的 `submitted_by` | 补进 permissions.json 和 `dev.versions.get` 的返回字段 |
| D-20 | 删除组织守卫的错误码 | 按 state-machines 前言改为 3103 |
| D-21、D-22 | MFA 规则、字段长度与密码强度 | 写进 authn-authz 和 catalog 的载荷约束 |
| O-G04、O-G24 | 吊销 Host Key 没有页面；没有 `admin.apps.unsuspend` | 补方法和页面入口 |
| O-G08、O-G12 | 运营账号首次登记 TOTP 的流程；TOTP 动态码错误时的错误码 | 补路由，并定义错误码 |
| D-02、D-10、D-12 | scope 申请入口不在 MVP1（随 MVP3 交付）；账号资料 MVP1 只读；没有 `orgs_create` 路由，用 `orgs` 页的创建弹窗 | 见 `mvp1-web-pages` design D4 |
| MVP1-A | 平台强制下架返回 3902，但审批页在 MVP2，MVP1 的待审批会在 24 h 后过期 | **已裁决（2026-11-02）**：MVP1 交付最小审批页（列表、批准、驳回），MVP2 补过滤、详情与顶栏徽标（`mvp1-web-pages` 任务 5.7） |
| MVP1-B | 发布门槛 `capabilities_approved`（3300）在 MVP1 过不去：能力申请与裁决都在 MVP3 | **已裁决（2026-11-02）**：种子套餐预批默认能力集，多声明的能力在提审时返回 3004；发布弹窗对该门槛只显示说明（任务 1.24） |
| MVP1-C | catalog 中 `dev.versions.upload` 的 `request_schema` 写成了响应结构 | 修正 catalog（任务 1.14） |
| O-C09 | 解除 `platform_offline` 的角色 | 以 state-machines 为准，收紧 permissions.json |
| O-C14、O-C22、O-C24、O-G19、O-G22 | permissions.json 的结构；PlatformAdmin 是否拥有全部权限；approvals 路由角色；种子角色是否只读；`admin.users.*` 载荷 | 统一修正 permissions.json 与 consoles §6.3 |

### 5.2 MVP2 开工前必须裁决

| 编号 | 问题 |
|---|---|
| W-01、W-02、W-03、W-19 | 申请限流口径（每 IP 还是每邮箱）、验证码契约、申请响应与进度查询、「24h expired」指什么（同 O-C21） |
| W-04、W-05 | 套餐数据由运营维护，官网是否改为读取 `public.plans.list`；价格展示 |
| W-06、W-12、W-14、W-15、W-16 | 案例页、公告维护入口与正文格式、语言代码（`en` 还是 `en-US`）、`VITE_APP_TITLE` 改为 Owl、「三端截图」 |
| D-11、D-19 | `dev.usage.get` 的返回结构与层级；多语言的读取和删除方法 |
| T-19、T-24、T-25、T-26、T-27、T-28、T-29 | 组织详情各页签没有读取方法；搜索结果跳转到无权页面；审计导出权限；审计过滤；导出任务无查询方法；统计参数；看板与用量响应形状 |
| T-30、T-31、T-34、T-35、T-37、T-39、T-53 | settings 提交体是否含 `auth_policy`；step-up 清单；Logo 上传；域名列表；i18n key 清单；`notify_channels` 结构；auditor 读 i18n 覆盖 |
| T-38 | `tenant.tombstone.request` 没有页面入口，返回形状未定义，租户无法跟踪审批 |
| T-40、T-41、T-43 | 推荐位按宿主限定与主键冲突；slot 目录与 revision；套餐变更是 Owner 职责但没有方法 |
| O-G01、O-G02、O-C17 | 平台复核工作台缺少 `admin.reviews.get` 和 checklist 模板来源；3202 在运营面几乎触发不了 |
| O-C01、O-C02、O-C03 | 路由 meta.roles 与方法权限不一致（Finance、Auditor） |
| O-C04、O-C05、O-C06、O-C07 | 第二审批动作集合；审批人规则；发起人如何查看自己发起的审批 |
| O-C10、O-C11、O-C12 | 站内信轮询间隔；租户切换器对哪些角色显示；套餐表单项数 |
| O-C20、O-G28、O-G29、O-G09 | 搜索与分析后端运维是否有 API；切回旧后端是否需要审批；统计查询参数；CSV 导出 |
| O-G03、O-G05、O-G07、O-G11、O-G15、O-G17、O-G20、O-G23、O-G25、O-G26、O-G27 | 租户详情各页签的方法、套餐设置载荷、首页聚合、审批过滤、域名驳回、审计过滤、抽审比例、删除在用套餐、组织详情、系统设置读取、紧急开关是否需要审批 |
| O-G10、O-G31、O-G32 | 通知模板主键、i18n 列表形状、MJML 编辑 |

### 5.3 MVP3 开工前必须裁决

| 编号 | 问题 |
|---|---|
| D-02、D-03 | scope 申请入口与权限错位；Webhook 内容在 credentials 和 webhooks 两个页签重叠 |
| W-08、W-09、W-10、W-11、W-13 | 「我的授权」的字段与一键撤销；同意页归 SDK UI Kit；H5 的品牌与离线缓存；下载与 CLI 信息 |
| T-09、T-22、T-23、T-32、T-36 | 能力申请与审核的关系、部分批准；终端用户封禁载荷与 PII 展示；`user_source_default` 字段名；可禁用 scope 目录的读取 |
| O-C23、O-G14、O-G18、O-G30 | 签名算法（RS256 还是 ES256）；issuer 列表与风控；常规轮换的载荷；弃用的 scope 能否恢复 |

### 5.4 无阶段归属（文档整理）

D-01（任务范围与路由树）、W-07（小程序广场）、O-G06（实时凭据签发，归 MVP5）、T-17（推送凭据，归 MVP5）、W-17（合规页，归 MVP4）。

## 6. 下一步

1. 评审本文，确认阶段归属。审核责任方已定（§1.1）。
2. 先裁决 T-01（MVP1 审核模式），它决定 MVP1 的上架主链路能否闭环。
3. 前端 MVP change 已建（见文首）。F 完成后创建各 MVP 的后端 change，按前端 change 任务中标出的方法依赖排序；后端方法就绪后，前端 E2E 从 mock 切到真实测试实例。
4. 开发者自助入驻已补进 MVP2（D2.6、T2.9，用户 2026-11-02 决定）。
