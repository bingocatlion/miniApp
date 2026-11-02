# Owl 平台运营后台 · 可点击原型

> 范围：平台运营方控制台（`apps/operations`，`ops.example.com`，企业网入口，JWT aud `mp-ops`）。
> 依据（权威）：`docs/mp-platform-架构与产品文档.source.md`（C、D、E、F、G、K、N、O、P、Q、Y、P27）、`docs/detailed-design/frontend/consoles.md`（§5、§6.3、§6.5、§7.2、§8、§9、§11、§12）、`docs/detailed-design/api/catalog.md`（§2、§5、§8b）、`docs/detailed-design/product/user-stories.md`、`docs/product/permissions.json`、`docs/detailed-design/security/authn-authz.md`、`docs/detailed-design/_conventions/error-codes.md`；补充参考 `db/state-machines.md`、`db/schema.md`、`services/mp-saas.md`、`mp-server.md`、`mp-search.md`、`mp-analytics.md`、`mp-notify.md`、`mp-auth.md`。
> 本原型不解决文档之间的契约冲突，只在页面上用黄色虚线框（`冲突 C-xx` / `缺口 G-xx`）标出，并在本文末尾汇总。

## 1. 如何使用

1. 直接用浏览器打开 `index.html`（`file://` 即可，无任何外部资源 / CDN）。
2. 页面顶部黄色条是**原型控制**（不是产品功能）：
   - **角色视角**：PlatformAdmin / PlatformReviewer / PlatformFinance / PlatformSecurity / PlatformAuditor / PlatformOps。菜单按 `consoles.md §6.3` 的 `meta.roles` 过滤（模拟后端 `auth.menu` 只下发可见项）；按钮按 `permissions.json` 计算 `buttons[]` 后用 `hasAuth(code)` 门控；读方法缺失的区块按 §6 隐藏，并以黄色虚线框标注被隐藏的原因（可用「显示门控标注」开关关闭）。也可在 URL 上加 `?role=ops` 等（short 名：admin / reviewer / finance / security / auditor / ops）。
   - **状态切换（§11）**：正常 / loading / empty / no-results / error 可重试（1003，保留旧数据 stale）/ error 不可重试（1302）/ 403（1103）/ conflict（3901，仅作用于带表单的区块）/ rate-limited（1005，倒计时并禁用写按钮）/ quota（1304）/ offline（顶部横幅，所有写按钮禁用）。
   - **下一次提交返回**：让下一次写操作返回 `3901 / 1103 / 1005 / 1003 / 1001 / 3103`，用后自动复位为成功。
3. 顶栏（产品功能）：租户切换器（只改请求头 `X-Tenant-Id`，带 `data-tenant-scope` 的跨租户列表会按租户过滤）、语言切换（zh-CN / en-US / ja-JP，原型只切换菜单、面包屑与顶栏文案，正文仍为中文）、MFA step-up 状态（点击可让其立即过期）、本人发起的待第二审批徽标、站内信、退出登录。
4. 角色、语言、租户、状态、step-up 有效期、本会话发起的审批保存在 `localStorage`（键前缀 `owl.ops.`），读写失败时页面仍可用。

## 2. 文件清单

| 文件 | 说明 |
|---|---|
| `index.html` | 站点地图（原型入口，每页一句用途） |
| `README.md` | 本文件 |
| `assets/style.css` | 共享样式（soybean-admin / NaiveUI 风格示意，含 1440 / 1280 / 1024 / 900 / 600 断点） |
| `assets/app.js` | 布局注入、角色门控、§11 状态、页签 / 弹窗 / 抽屉 / toast / 倒计时、租户切换、站内信、写操作统一流程 `Owl.act` |
| `assets/perms.js` | 由 `docs/product/permissions.json` 用 `jq` 机械导出的 `admin.*` 方法 → 角色 / `secondApprover` 表（不手改） |
| 其余 `*.html` | 每个路由一页，见 §3 |

## 3. 页面表

“读 / 写方法”列中 **R:** 为页面读取的 query 方法（§6.5），**W:** 为写方法；“按钮码”= 方法 ID（catalog 规则：前端按钮码 = 方法 ID）。

| 页面 | 路由名 | 文件 | 用途 | 读 / 写 catalog 方法 ID | 按钮码 | 用户故事编号 |
|---|---|---|---|---|---|---|
| 登录 | `login`（`/login/:module(pwd-login\|totp)?`，constant，blank） | `login.html` | 口令登录 + 强制 TOTP（无注册） | W: `auth.login`；登录后 R: `auth.user_info`、`auth.menu` | `auth.login` | 无专属故事（架构 Y 节、authn-authz §1 / §7） |
| 首页看板 | `home` | `home.html` | 租户数、小程序数、待复核、待审批、平台 DAU 趋势、后端健康卡 | R: `admin.tenants.list`、`admin.apps.list`、`admin.reviews.list`、`admin.approvals.list`、`admin.analytics.query`、`admin.system.health` | — | 无专属故事（K「全局看板」） |
| 租户 | `tenants` | `tenants.html` | 租户列表、开通、编辑、改套餐、封禁 / 解封 / 墓碑化 | R: `admin.tenants.list`；W: 见按钮码 | `admin.tenants.create`、`admin.tenants.update`、`admin.tenants.plan.set`、`admin.tenants.suspend`、`admin.tenants.unsuspend`、`admin.tenants.tombstone` | US-TNT-02/03/04；AC-TNT-03/06/07/08 |
| 租户详情 | `tenants_detail`（`/tenants/detail/:tnt`） | `tenants_detail.html` | 套餐配额 / 域名 / 成员 / 用量 / 审计 页签 | R: `admin.tenants.get`、`admin.domains.list`、`admin.audit.list` | 同 `tenants` | US-TNT-03/04；AC-TNT-06/07/08 |
| 租户申请 | `tenant-applications` | `tenant-applications.html` | 官网申请审批 | R: `admin.tenant_applications.list` | `admin.tenant_applications.decide` | US-TNT-01/02；AC-TNT-01/02/03 |
| 套餐模板 | `plans` | `plans.html` | 套餐模板与配额项 | R: `admin.plans.list`、`admin.plans.get` | `admin.plans.create`、`admin.plans.update`、`admin.plans.delete` | US-TNT-03；AC-TNT-06、AC-SET-04、AC-ANA-02 |
| 域名与证书 | `domains` | `domains.html` | 租户自定义域名证书激活 | R: `admin.domains.list` | `admin.domains.activate` | US-SET-03；AC-SET-03 |
| 平台复核队列 | `reviews` | `reviews.html` | stage=platform 队列、领取 / 释放、抽审标签 | R: `admin.reviews.list` | `admin.reviews.claim`、`admin.reviews.release`（`admin.realtime.credentials.issue`，feature im，默认构建不含） | US-REV-03；AC-REV-06/07/09/13 |
| 复核工作台 | `reviews_detail`（`/reviews/detail/:id`） | `reviews_detail.html` | 包信息、校验报告、能力差异、checklist、裁决 | R: `admin.reviews.list`（无 `get`，见 G-01） | `admin.reviews.claim`、`admin.reviews.release`、`admin.reviews.decide` | US-REV-03/04；AC-REV-05/06/07/08/11/13/14 |
| 跨租户小程序 | `apps` | `apps.html` | 全平台小程序、强制下架、封禁、恢复 | R: `admin.apps.list`、`admin.apps.get` | `admin.apps.force_offline`、`admin.apps.suspend`、`admin.apps.restore` | US-LST-03；AC-LST-04/05/06/08 |
| 开发者组织 | `developer-orgs` | `developer-orgs.html` | 跨租户组织封禁 / 解封 | R: `admin.developer_orgs.list` | `admin.developer_orgs.suspend`、`admin.developer_orgs.unsuspend` | US-ORG-03（租户面同类故事）；AC-ORG-09 |
| 双人审批 | `approvals` | `approvals.html` | 高危动作审批队列 | R: `admin.approvals.list` | `admin.approvals.approve`、`admin.approvals.reject` | AC-TNT-07/08、AC-LST-04、AC-ANA-05 |
| 控制台账号 | `users` | `users.html` | 运营人员账号 | R: `admin.users.list`、`admin.users.get` | `admin.users.create`、`admin.users.update`、`admin.users.disable`、`admin.users.enable`、`admin.users.reset_password` | 无专属故事（K「权限」） |
| 角色 | `access_roles`（`/access/roles`） | `access_roles.html` | 角色与用户分配 | R: `admin.roles.list` | `admin.roles.create`、`admin.roles.update`、`admin.roles.delete`、`admin.roles.assign`、`admin.roles.unassign` | 无专属故事（K「权限」） |
| Casbin 策略 | `access_policies`（`/access/policies`） | `access_policies.html` | 策略 p 行 | R: `admin.policies.list` | `admin.policies.create`、`admin.policies.delete` | 无专属故事（K「权限」） |
| 菜单与同步 | `access_menus`（`/access/menus`） | `access_menus.html` | 三面菜单树与策略同步 | R: `admin.menus.list` | `admin.menus.create`、`admin.menus.update`、`admin.menus.delete`、`admin.menus.sync_policies` | 无专属故事（K「权限」） |
| scope 目录 | `oauth_scopes`（`/oauth/scopes`） | `oauth_scopes.html` | scope 目录（不可删除） | R: `admin.scopes.list` | `admin.scopes.create`、`admin.scopes.update`、`admin.scopes.deprecate` | 无专属故事（K「授权中心运维」） |
| 签名密钥 | `oauth_keys`（`/oauth/keys`） | `oauth_keys.html` | JWKS 计划轮换 / 紧急轮换 | R: `admin.signing_keys.list` | `admin.signing_keys.rotate` | 无专属故事（K「授权中心运维」） |
| 搜索运维 | `search-ops` | `search-ops.html` | 索引列表、健康、重建 | R: `admin.search.indexes.list`、`admin.search.indexes.health` | `admin.search.indexes.rebuild` | US-SRCH-02；AC-SRCH-03/04/06 |
| 分析运维 | `analytics-ops` | `analytics-ops.html` | 分析后端、切换、补数 | R: `admin.analytics.backend.get` | `admin.analytics.backend.switch`、`admin.analytics.backend.backfill` | US-ANA-03；AC-ANA-04/05 |
| 全局看板 | `analytics` | `analytics.html` | 全平台 / 按租户统计 | R: `admin.analytics.query` | — | US-ANA-02（租户面同类）；AC-ANA-02/04/06 |
| 全平台审计 | `audit` | `audit.html` | 审计查询、详情、导出 | R: `admin.audit.list` | `admin.audit.export` | US-AUD-02；AC-AUD-01/02/04 |
| 后端词条 | `i18n` | `i18n.html` | 后端消息词条热更新 | R: `admin.i18n.messages.list` | `admin.i18n.messages.put`、`admin.i18n.messages.delete` | US-I18N-03；AC-I18N-01/03 |
| 通知模板 | `notify-templates` | `notify-templates.html` | 邮件 / 站内模板 | R: `admin.notifications.templates.list`、`admin.notifications.templates.get` | `admin.notifications.templates.put`、`admin.notifications.templates.delete` | 无专属故事（K「系统」） |
| 系统 | `system` | `system.html` | 健康、指标、后端选择、platform_settings | R: `admin.system.health`、`admin.system.metrics` | `admin.system.settings` | 无专属故事（K「系统」）；AC-I18N-03 |
| 站内信（全局组件） | —（顶栏 `GlobalInbox`） | 所有页面 | 铃铛 + 抽屉 | R: `admin.inbox.list` | `admin.inbox.mark_read` | AC-SET-07 |
| 退出登录（全局） | —（顶栏） | 所有页面 | 吊销会话后清本地 | — | `auth.logout` | — |

共 **25** 个产品页面（`login` + §6.3 的 24 个路由），另有 `index.html` 原型入口。catalog §5 的 `admin.*` 方法在上表中全部出现，唯一例外是 `admin.host_apps.keys.revoke`（无页面，见 G-04）。

## 4. 高危动作与审批流程

### 4.1 统一写操作流程（`Owl.act`）

```
点击写按钮（data-perm=方法 ID）
  → 前端门控 hasAuth(code)；不满足：危险动作禁用 + title「需要 X（当前 Y）」，其余隐藏
  → ① 填写 / 确认弹窗：表单（来自 <template>）、原因（危险动作必填 ≥ 5 字 ≤ 500 字）、输入对象名二次确认
  → ② MFA step-up：admin.* 全部写操作与 admin.approvals.approve 需 5 分钟内 TOTP
       服务端返回 1104 MfaRequired + details.challenge_id → 弹 TOTP → 通过后 5 分钟内免验
  → ③ 结果：
       · 普通动作：code 0 → toast
       · 双人审批动作：HTTP 202 + 3902 SecondApprovalRequired + details.approval_id
           → NResult「已登记，待第二审批（approval_id）」，动作未执行
           → 顶栏徽标 +1（useApprovalStore，15 s 轮询 admin.approvals.list 按 approval_id 匹配）
       · 错误：3901（保留输入 + 查看最新）/ 1103 / 1005（Retry-After 倒计时）/ 1003（可重试）/ 1001（字段回填）
```

### 4.2 双人审批

- 状态机（state-machines §8）：`pending → approved → executed`；`pending → rejected / expired（24h）`。
- 审批人 ≠ 申请人（DB 约束 `ck_two_person`）；`approvals` 页本人发起的行高亮并禁用批准 / 拒绝，title「requested_by = me」。
- 批准需 MFA step-up；批准后系统以审批人身份幂等执行原动作；执行失败整笔回滚、审批仍为 `pending` 并返回该错误码（mp-server §14.6）。
- 原型中走 3902 的动作：

| 动作 | 方法 ID | 页面 | 依据 |
|---|---|---|---|
| 平台强制下架 | `admin.apps.force_offline` | `apps` | catalog §5、permissions.json、SM §3 / §8、AC-LST-04 |
| 封禁租户 | `admin.tenants.suspend` | `tenants`、`tenants_detail` | catalog §5、permissions.json、SM §5 / §8、AC-TNT-07 |
| 解封租户 | `admin.tenants.unsuspend` | `tenants` | catalog §5、permissions.json（SM §8 未列，见 C-05） |
| 租户墓碑化 | `admin.tenants.tombstone` | `tenants` | catalog §5、permissions.json、SM §5 / §8 |
| 跨租户封禁开发者组织 | `admin.developer_orgs.suspend` | `developer-orgs` | SM §8、authn-authz §7、mp-server §14.6（permissions.json 未标，见 C-04） |
| 签名密钥紧急轮换 | `admin.signing_keys.rotate{emergency:true}` | `oauth_keys` | catalog §5、authn-authz §6、mp-auth §12（permissions.json 未标，见 C-04） |
| 分析后端切换 | `admin.analytics.backend.switch` | `analytics-ops` | catalog §5、AC-ANA-05、SM §8（permissions.json 未标，见 C-04） |
| 实时窗取证会话 | `admin.realtime.credentials.issue` | `reviews` / `reviews_detail` 抽屉（feature im） | catalog §5、permissions.json（SM §8 未列，见 C-04） |

### 4.3 复核工作台规则（consoles §7.2，ops 同构 `stage=platform`）

| 规则 | 码 | 原型表现 |
|---|---|---|
| 不能审核本人提交 | `3202 ReviewerConflict` | 队列中本人提交行「领取」禁用，title「不能审核本人提交（3202）」；工作台场景「本人提交」 |
| 未领取不能裁决 | `3204 ReviewNotClaimed` | 未领取时右栏整体禁用并提示「先领取」 |
| 已裁决 | `3201 ReviewAlreadyDecided` | 刷新并转只读 |
| 他人已领取 | （领取被拒绝） | 显示领取人与 2h 自动释放倒计时 |
| checklist 必填未勾 | `1001 InvalidParams` | 字段级错误 |
| 并发修订 | `3901 RevisionConflict` | 冲突态，保留输入 |
| 超过 `due_at` | review `expired`（仅标记） | 倒计时标红，仍可裁决 |

## 5. 角色可见性矩阵

图例：**●** 菜单可见且可读写；**○** 菜单可见、只读；**◐** 菜单可见，但主列表 / 主区块的读方法不在该角色 `buttons[]`，按 §6 被隐藏（文档冲突所致）；**—** 菜单不下发，直接访问显示 403。

| 路由 | PlatformAdmin | PlatformReviewer | PlatformFinance | PlatformSecurity | PlatformAuditor | PlatformOps |
|---|---|---|---|---|---|---|
| `home` | ◐（无后端健康卡） | ◐（仅小程序数、待复核） | ◐（几乎全部卡片隐藏） | ◐（小程序数、待审批） | ◐（待审批、DAU） | ◐（仅后端健康卡） |
| `tenants` / `tenants_detail` | ● | — | ◐（C-01） | ◐（C-01；有封禁按钮权限但无列表） | ◐（C-01） | — |
| `tenant-applications` | ● | — | — | — | — | — |
| `plans` | ● | — | ● | — | — | — |
| `domains` | — | — | — | — | — | ● |
| `reviews` / `reviews_detail` | ● | ● | — | — | — | — |
| `apps` | ● | ○ | — | ● | ◐（C-02） | — |
| `developer-orgs` | ● | — | — | ● | — | — |
| `approvals` | ● | —（C-07） | —（C-07） | ● | ○ | —（C-07） |
| `users`、`access_*`、`oauth_scopes`、`i18n`、`notify-templates` | ● | — | — | — | — | — |
| `oauth_keys`、`search-ops`、`analytics-ops`、`system` | — | — | — | — | — | ● |
| `analytics` | ○ | — | ◐（C-03） | — | ○ | — |
| `audit` | ●（导出） | — | — | ●（导出） | ●（导出） | — |

按钮级（permissions.json）要点：`admin.tenants.plan.set` = Admin / Finance；`admin.tenants.suspend/unsuspend` = Admin / Security；`admin.tenants.tombstone`、`create`、`update` = Admin；`admin.apps.force_offline/suspend/restore` = Admin / Security；`admin.approvals.approve/reject` = Admin / Security；`admin.host_apps.keys.revoke` = Security（无页面）。

## 6. 假设

1. **视觉**：文档只规定 soybean-admin v2.3 + NaiveUI 组件，未给视觉稿；原型用 soybean 默认主色 `#646cff`、左侧菜单 + 顶栏布局示意，组件外观仅模拟 NDataTable / NModal / NDrawer / NTabs / NResult 等。
2. **布局注入**：侧栏、顶栏、原型控制条由 `assets/app.js` 在运行时注入；每个 HTML 文件只包含该路由的正文（`<main id="page">`）。
3. **角色 → 示例账号**：Admin 林骁 `lin.xiao`、Reviewer 周岚 `zhou.lan`、Finance 钱语 `qian.yu`、Security 韩锋 `han.feng`、Auditor 宋雯 `song.wen`、Ops 高云 `gao.yun`；用于演示「本人发起 / 本人提交」规则。
4. **approvals 的 meta.roles**：consoles §6.3 写作「对应角色」，原型取 `admin.approvals.list` 的角色（Admin / Security / Auditor）。
5. **双人审批判定**：只要任一设计文档（catalog / SM §8 / authn-authz §7 / mp-server §14.6）要求第二审批，原型就走 3902，并在页面标出与 permissions.json 的差异（C-04）。
6. **step-up**：authn-authz §7 规定 `admin.*` 全部写操作需 step-up，原型对所有写按钮（包括领取 / 裁决）一律执行；5 分钟有效期在顶栏显示。
7. **种子角色 / 种子策略只读**：authn-authz §4 只说种子策略只读；种子角色也按只读展示（G-19）。
8. **语言切换**：只切换菜单、面包屑、顶栏文案以演示 `route.*` 词条；正文词条 `page.*` 未做三语。
9. **租户切换器**：对全部运营角色显示（consoles §1 布局「base + 顶栏租户切换器」），与架构 K 节「PlatformAdmin 顶栏有租户切换器」的差异见 C-11。
10. **示例数据**：全部为虚构；时间按 2026-11 前后编排；ID 用 `mp_tnt_` / `mp_app_` / `rv_` / `apv_` 等前缀示意。
11. **TOTP 错误**：原型输入 `000000` 模拟动态码错误；错误码未定义（G-12）。

## 7. 文档缺口与冲突

> 原型**不解决**以下问题，只在相关页面用黄色虚线框标注同一编号。编号不连续是刻意的：C-13/15/16/18/19 与 G-13/16 在核对中已合并到其他条目。

### 7.1 冲突（文档之间说法不一致）

| 编号 | 冲突 | 涉及文档 | 原型表现 / 页面 |
|---|---|---|---|
| C-01 | `tenants` / `tenants_detail` 的 meta.roles 为 PlatformAdmin、Finance、Auditor、Security，但 `admin.tenants.list/get` 只授予 PlatformAdmin | consoles §6.3 ↔ catalog §5 / permissions.json | 三类角色可进入页面，但列表按 §6 读门控被隐藏；`tenants`、`tenants_detail` |
| C-02 | `apps` 的 meta.roles 含 PlatformAuditor，但 `admin.apps.list/get` 不含 Auditor | consoles §6.3 ↔ catalog §5 | Auditor 进入后列表被隐藏；`apps` |
| C-03 | `analytics` 的 meta.roles 含 PlatformFinance，但 `admin.analytics.query` 只授予 Admin / Auditor | consoles §6.3 ↔ catalog §5 | Finance 进入后整页内容被隐藏；`analytics` |
| C-04 | 第二审批动作集合不一致。SM §8、authn-authz §7、mp-server §14.6 列出：平台强制下架、封禁租户、跨租户封禁开发者组织、租户 tombstone、签名密钥紧急轮换、分析后端切换。permissions.json 的 `secondApprover` 只标在 `apps.force_offline`、`tenants.suspend/unsuspend/tombstone`、`realtime.credentials.issue` 上：缺 `developer_orgs.suspend`、`signing_keys.rotate`、`analytics.backend.switch`，多出 `tenants.unsuspend`、`realtime.credentials.issue` | SM §8 / authn-authz §7 / mp-server §14.6 ↔ permissions.json ↔ catalog §5 | 任一文档要求即走 3902，并标注来源；`developer-orgs`、`oauth_keys`、`analytics-ops`、`reviews` |
| C-05 | `admin.tenants.unsuspend` 是否需要第二审批：catalog 与 permissions.json 要求，SM §5 / §8 未列 | catalog §5 ↔ state-machines §5 / §8 | 按需要处理；`tenants` |
| C-06 | 审批人角色：mp-server §14.6 规定为“发起该动作所需角色或 platform_admin”，authn-authz §7 规定为“同级或 PlatformAdmin”，而 `admin.approvals.approve` 只授予 Admin / Security。结果是 PlatformOps 发起的分析切换、密钥紧急轮换只能由 PlatformAdmin 批准，Security 虽有 approve 权限却不是合格审批人；realtime 的 `secondApprover` 却含 Security | mp-server §14.6 ↔ authn-authz §7 ↔ permissions.json | 每行显示“允许审批人”和“实际可调 approve 的角色”，不合格时禁用；`approvals` |
| C-07 | PlatformOps、Reviewer、Finance 会发起或涉及审批，但没有 `admin.approvals.list`，useApprovalStore 无法轮询自己审批的状态；`approvals` 路由的 meta.roles 写作“对应角色”，没有具体值 | consoles §6.3 / §8 ↔ permissions.json | 原型 meta.roles 取 Admin / Security / Auditor（假设 4）；`approvals`、`analytics-ops`、`oauth_keys` |
| C-08 | 架构 E 节矩阵中 PlatformSecurity 的强制下架、封禁租户是“ok”（无第二审批），只有 PlatformAdmin 标“第二审批”；AC-LST-04、catalog 规定任何发起人一律双人审批 | 架构 E ↔ user-stories AC-LST-04 / catalog §5 | 一律 3902；`apps`、`tenants` |
| C-09 | 解除 `platform_offline`：SM §3 规定只有 PlatformAdmin 可以，`admin.apps.restore` 却授予 Admin / Security | state-machines §3 ↔ catalog §5 | 按 permissions.json 门控并标注；`apps` |
| C-10 | 站内信轮询间隔：consoles §6 为 60 s，mp-notify §7 为 30 s（`page_size=1`） | consoles §6 ↔ mp-notify §7 | 抽屉内写 60 s；全局 |
| C-11 | 租户切换器：架构 K 节为“PlatformAdmin 顶栏有租户切换器”，consoles §1 为 ops 布局统一带切换器 | 架构 K ↔ consoles §1 | 对全部角色显示（假设 9）；全局 |
| C-12 | 套餐表单项数：consoles §6.3 写“13 项配额”，架构 D 表有 15 行，`tenant_plan` 有约 24 列 | consoles §6.3 ↔ 架构 D ↔ schema §3 | 表单列出 schema 全部列；`plans` |
| C-14 | user-stories 附录 A 规定 permissions.json 有 `roles`、`routes` 键，实际文件只有 `roleSets`、`methods`，路由级角色只能取自 consoles §6.3 | user-stories 附录 A ↔ permissions.json | `access_policies`、`access_menus` |
| C-17 | 3202（不能审本人提交）在运营面几乎触发不了：运营账号（`account_kind=operator`）与提交版本的开发者账号是两套用户 | consoles §7.2 / SM §2 ↔ authn-authz §1 | 仍按要求演示“本人提交”场景并标注；`reviews`、`reviews_detail` |
| C-20 | 架构 K 节把“切换 Typesense / Meilisearch”“分析保留期”列为运营后台功能，但没有对应 API；mp-search §9 规定换引擎靠改配置、全量重建、重启 | 架构 K ↔ catalog §5 ↔ mp-search §9 | 只读视图并标注；`search-ops`、`analytics-ops` |
| C-21 | user-stories §1 边界写“审批 24h 未处理 → expired”，`tenant_application.state` 却只有 submitted / approved / rejected（这句话可能指的是 approval） | user-stories §1 ↔ schema §3 | `tenant-applications` |
| C-22 | authn-authz §4 规定 `platform_admin` 拥有“以上全部”，permissions.json 中 13 个 PlatformOps 方法（`admin.domains.*`、`admin.signing_keys.*`、`admin.search.indexes.*`、`admin.analytics.backend.*`、`admin.system.*`）不含 PlatformAdmin | authn-authz §4 ↔ permissions.json | 按 permissions.json：Admin 看不到运维页；`access_roles`、§5 矩阵 |
| C-23 | 签名算法：authn-authz §6 为“RSA-2048 / ES256”，mp-auth §3 / §12 只支持 RS256 | authn-authz §6 ↔ mp-auth | `oauth_keys` |
| C-24 | `approvals` 的 meta.roles“对应角色”无法写进菜单种子 `routers.roles[]` | consoles §6.3 ↔ §5.1 | `access_menus` |

### 7.2 缺口（文档没有给出契约或规则）

| 编号 | 缺口 | 页面 |
|---|---|---|
| G-01 | 没有 `admin.reviews.get`：复核工作台缺少单条读取方法，包结构、校验报告、能力差异、历史的数据来源未定义（租户面有 `tenant.reviews.get`） | `reviews_detail` |
| G-02 | 平台复核 checklist 模板来源未定义：`review_template.tenant_id` 可为空，但没有 `admin.review_templates.*` | `reviews_detail` |
| G-03 | `tenants_detail` 的成员、用量、域名、审计页签没有对应的 admin 方法（或租户过滤参数）；K 节“租户所有者任命”没有 API | `tenants_detail` |
| G-04 | `admin.host_apps.keys.revoke`（PlatformSecurity）不在 §6.3 任何页面的按钮码中，也没有跨租户 Host Key 列表方法；CI `check-route-methods` 会失败 | `apps` |
| G-05 | `admin.tenants.plan.set` 的载荷未定义（是否支持租户级配额覆盖、是否带 `expected_revision`） | `tenants`、`tenants_detail` |
| G-06 | `admin.realtime.credentials.issue` 没有路由，只能作为工作台抽屉（feature im，默认构建不含） | `reviews`、`reviews_detail` |
| G-07 | 首页没有聚合读方法，只能用各列表的 total 拼出统计，而且每张卡片都有角色门控 | `home` |
| G-08 | ops 路由树没有账号 / MFA 登记页（login 只有 pwd-login、totp），运营人员首次 TOTP 登记与改密入口未定义 | `login` |
| G-09 | 架构 Q 节写“平台导出 CSV”，catalog 没有 `admin.analytics.export` | `analytics` |
| G-10 | 通知模板接口用 `{id}`，表主键是 `(template, locale, tenant_id)`；租户覆盖靠 `X-Tenant-Id` | `notify-templates` |
| G-11 | `admin.approvals.list` 没有过滤参数，也没有 `admin.approvals.get`，只能在客户端按 approval_id 匹配 | `approvals` |
| G-12 | TOTP 动态码错误时返回什么错误码未定义（1104 表示“需要 MFA”，1100 表示口令错误） | `login`、step-up 弹窗 |
| G-14 | K 节授权中心运维中的“issuer 列表”“异常授权风控”没有 API 和路由 | `oauth_scopes`、`oauth_keys` |
| G-15 | 域名只有 `activate`，没有驳回 / 下线（K 节写的是“自定义域名审核”）；`admin.domains.activate` 的载荷未定义，原型按 mp-saas §6 假设为 `{cert_ref}` | `domains` |
| G-17 | `admin.audit.list` 的过滤参数未定义；`audit_log` 没有类别列，AUTH / ADMIN / STATE 等类别只能从 action 推导 | `audit`、`tenants_detail` |
| G-18 | `admin.signing_keys.rotate{emergency}` 的载荷只出现在 authn-authz / mp-auth；不带 emergency 的手动“常规轮换”做什么、是否带租户参数都未定义（mp-auth §12 由 worker 自动轮换） | `oauth_keys` |
| G-19 | 种子角色是否只读未说明（只说种子策略只读） | `access_roles` |
| G-20 | K 节“抽审比例”只能通过套餐的 `platform_sample_ratio` 设置，没有单独的 API | `plans` |
| G-21 | 推荐位只有租户面的 `tenant.featured.*`，运营面没有，原型未做 | `apps` |
| G-22 | `admin.users.*` 的载荷未定义（字段，以及创建时能否指定角色） | `users` |
| G-23 | 删除仍有租户在用的套餐（`admin.plans.delete`）时怎么处理未定义：拒绝，还是迁到 `default_plan_id` | `plans` |
| G-24 | catalog 只有 `admin.apps.suspend`，没有 `admin.apps.unsuspend`，平台封禁的小程序无法在运营面解封（SM §3 允许 Security 解封） | `apps` |
| G-25 | 没有 `admin.developer_orgs.get`，看不了单个组织详情 | `developer-orgs` |
| G-26 | `admin.system.settings` 只有 PATCH，没有读取 `platform_settings` 的方法，编辑器的初值和各键的 revision 从哪里来未定义 | `system` |
| G-27 | `kill.*` 紧急开关影响全平台，但不在 SM §8 高危清单内，是否需要双人审批未说明（原型按普通写操作 + step-up 处理） | `system` |
| G-28 | 在 `dual_write_until` 前把分析后端切回原后端，是否算 `analytics.backend_switch`、是否需要第二审批未说明 | `analytics-ops` |
| G-29 | `admin.analytics.query` 只定义了 `?tenant=`，没有按小程序、起止日期、group_by 的参数（开发者面有） | `analytics` |
| G-30 | 弃用的 scope 能否恢复未定义（`deprecate` 是否可逆、`update` 能否改回） | `oauth_scopes` |
| G-31 | `admin.i18n.messages.list` 的响应形状未定义：是否同时返回 toml 默认值、是否标出缺失的语言 | `i18n` |
| G-32 | 通知模板要求在管理端把 MJML 编译后存储，但没有 MJML 编辑设计，也没有每个模板的参数清单来源 | `notify-templates` |

## 8. 已知局限

- 分页、搜索、筛选按钮只是静态示意；表格数据写在 HTML 里，不随筛选变化（租户切换器过滤除外）。
- `analytics` 的启动量 SVG 图不跟随租户切换器（只有表格行支持过滤）。
- 系统租户的审批行用 `data-tenant="mp_tnt_00000000"`，选中某个具体租户后这些行会被隐藏。
- `notify-templates` 中的租户覆盖行在未选租户时仍然显示。
- 正文没有做三语，语言切换只影响菜单与顶栏。
