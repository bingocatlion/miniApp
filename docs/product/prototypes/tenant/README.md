# Owl 租户管理平台 · 可点击原型

> 范围：租户（企业客户）使用的控制台（`apps/tenant`，`console.example.com` + 租户自定义域名，API `/api/v1/tenant`，JWT aud `mp-tenant`）。
> 依据（权威）：`docs/detailed-design/frontend/consoles.md`（§2、§4、§5、§6、§6.2、§6.5、§7.2、§7.5、§8–§12）、`docs/contracts/catalog.json`（`tenant.*` 共 68 个方法）、`docs/detailed-design/api/catalog.md`（§1、§2、§4、§8b）、`docs/product/permissions.json`、`docs/detailed-design/product/user-stories.md`、`docs/detailed-design/security/authn-authz.md`、`docs/detailed-design/db/state-machines.md`、`docs/detailed-design/_conventions/error-codes.md`；补充参考 `db/schema.md`、`services/mp-review.md`、`mp-saas.md`、`mp-identity.md`、`mp-developer.md`、`mp-release.md`、`mp-miniapp.md`、`docs/mp-platform-架构与产品文档.source.md`（D、E、G、J、P27 节）、`docs/product/frontend-dev-plan.md` §1.1。
> **2026-11-02 用户决定**：MVP1 的单级审核由租户承担，租户的 `reviews` / `reviews_detail` 是第一级审核，也是 MVP1 唯一的一级；运营后台的平台复核是第二级，放到 MVP2。因此审核工作台是本原型做得最完整的页面。
> 本原型不解决文档之间的冲突，只在页面上用黄色虚线框（`T-xx 冲突` / `T-xx 缺口`）标出，并在本文 §7 汇总。编号前缀 `T-` 供 `frontend-dev-plan.md` §5 引用（与 `W-`、`D-`、`O-C`、`O-G` 并列）。

## 1. 如何使用

1. 直接用浏览器打开 `index.html`（`file://` 即可，无任何外部资源 / CDN）。
2. 页面顶部黄色条是**原型控制**（不是产品功能），约定与运营后台原型一致：
   - **角色视角**：TenantOwner / TenantAdmin / TenantReviewer / TenantHostAdmin / TenantAuditor（`permissions.json` 的 `roleSets.TenantAll`）。菜单按 consoles §6.2 的 `meta.roles` 过滤（模拟后端 `auth.menu` 只下发可见项）；按钮按 `permissions.json` 计算 `buttons[]` 后用 `hasAuth(code)` 门控（危险动作禁用 + title 原因，其余隐藏，§5.2）；读方法不在 `buttons[]` 中的区块按 §6 隐藏，并以黄色虚线框说明原因（可用「显示门控标注」关闭）。URL 上加 `?role=owner|admin|reviewer|host|auditor` 也可切换。
   - **状态切换（§11）**：正常 / loading / empty / no-results / error 可重试（1003，保留旧数据 stale）/ error 不可重试（1301 租户被封禁）/ 403（1103）/ conflict（3901，只作用于带表单的区块）/ rate-limited（1005，倒计时并禁用写按钮）/ quota（1304）/ offline（顶部横幅，所有写按钮禁用）。
   - **下一次提交返回**：让下一次写操作返回 `3901 / 1103 / 1005 / 1003 / 1001 / 3103 / 1304`，以及审核专用的 `3202 / 3204 / 3201`；用后自动复位为成功。
   - **品牌预览（§10）**：模拟 `public.tenant_branding.get?domain=` 的不同返回：星河零售（自定义域名，默认）、青禾医疗（企业版，带 `auth_issuer` → 登录页出现 SSO 按钮，三种语言）、平台默认品牌（`console.example.com`）、低对比主色 `#ffd400`（按 WCAG AA 自动改用深色字）、品牌接口失败 3 次（默认品牌 + 警告条）、域名未绑定（1300 → 404 风格页）。URL 上加 `?brand=xinghe|qinghe|owl|lowcon|failed|unbound` 也可切换。
3. 顶栏（产品功能）：当前访问域名、套餐标签、语言切换（zh-CN / en-US / ja-JP，可选项受品牌 `locales[]` 限制；原型只切换菜单、面包屑与顶栏文案）、MFA step-up 状态（点击可让其立即过期）、站内信（`tenant.inbox.list` / `mark_read`）、退出登录。租户管理平台**不提供租户切换**（架构 J 节）。
4. 角色、语言、品牌、状态、step-up 有效期、已读站内信保存在 `localStorage`（键前缀 `owl.tnt.`），读写失败时页面仍可用。
5. 审核工作台右上方另有「原型场景」切换：未领取、本人已领取、本人已领取（抽审命中）、已过 due_at、他人已领取、已裁决（3201）、开发者已撤回、本人提交（3202）。

## 2. 文件清单

| 文件 | 说明 |
|---|---|
| `index.html` | 站点地图（原型入口，每页一句用途，含按角色 / 品牌的快速入口） |
| `README.md` | 本文件 |
| `assets/style.css` | 共享样式：复制自 `operations/assets/style.css`，追加 `--on-primary`（品牌主色上的字色）、品牌 Logo、审核工作台、拖拽排序、品牌预览样式 |
| `assets/app.js` | 由 `operations/assets/app.js` 改写：布局注入、角色门控（含“仅 TenantOwner”“TenantHostAdmin 只见本人宿主”“本人提交”附加条件）、§11 状态、品牌注入、页签 / 弹窗 / 抽屉 / toast / 倒计时、站内信、写操作统一流程 `Owl.act`（含 SecretRevealModal） |
| `assets/perms.js` | 由 `docs/product/permissions.json` 机械导出：只取 `tenant.*` 方法，`@TenantAll` 等 roleSets 展开为角色列表，保留 `conditions`。不手改。导出命令：`python3 -c "import json;p=json.load(open('docs/product/permissions.json'));…"`（见文件头注释：遍历 `methods` 中以 `tenant.` 开头的键，`roles` 中 `@X` 展开为 `roleSets[X]`） |
| 其余 `*.html` | 每个路由一页（含 `login`、`403`、`404`、`500`），见 §3 |

## 3. 页面表

“读 / 写方法”列中 **R:** 为页面读取的 query 方法（§6.5），**W:** 为写方法；“按钮码”= 方法 ID（catalog 规则：前端按钮码 = 方法 ID）。

| 页面 | 路由名 | 文件 | 用途 | 读 / 写 catalog 方法 ID | 按钮码 | 用户故事编号 |
|---|---|---|---|---|---|---|
| 登录 | `login`（`/login/:module(pwd-login\|reset-pwd\|totp)?`，constant，blank） | `login.html` | 口令登录、找回口令、TOTP；品牌 Logo / 主色 / 语言 / SSO 注入 | W: `auth.login`、`auth.password.reset`；登录后 R: `auth.user_info`、`auth.menu`、`tenant.i18n_overrides.list` | `auth.login`、`auth.password.reset` | US-TNT-05、US-I18N-01；AC-TNT-04/05、AC-SET-06 |
| 租户看板 | `home` | `home.html` | 6 个统计卡、DAU / MAU、按宿主启动、版本分布、更新漏斗、配额卡（§7.5） | R: `tenant.dashboard.get`、`tenant.analytics.query`、`tenant.usage.get` | — | US-ANA-02；AC-ANA-02/04/06 |
| 宿主 App | `host-apps` | `host-apps.html` | 宿主列表、登记、编辑、暂停 / 恢复 | R: `tenant.host_apps.list`；W: 见按钮码 | `tenant.host_apps.create`、`tenant.host_apps.update`、`tenant.host_apps.suspend`、`tenant.host_apps.unsuspend` | US-HOST-01；AC-HOST-01/08 |
| 宿主详情 | `host-apps_detail`（`/host-apps/detail/:host`，`?tab=profile\|keys\|bindings\|push`） | `host-apps_detail.html` | 资料、Host Key（签发 / 轮换 / 吊销，secret 一次展示）、本宿主上架绑定、推送凭据（feature im） | R: `tenant.host_apps.get`、`tenant.host_apps.keys.list`、`tenant.host_bindings.list` | `tenant.host_apps.update`、`tenant.host_apps.keys.create`、`tenant.host_apps.keys.rotate`、`tenant.host_apps.keys.revoke`、`tenant.host_bindings.decide`、`tenant.host_apps.push_credentials.put`、`tenant.host_apps.push_credentials.delete` | US-HOST-01/02/03；AC-HOST-02/03/04/06/07/08 |
| 上架绑定 | `host-bindings` | `host-bindings.html` | 待批准的「小程序上架到宿主」申请 | R: `tenant.host_bindings.list` | `tenant.host_bindings.decide` | US-HOST-03；AC-HOST-06/07、AC-REL-02 |
| 开发者组织 | `developer-orgs` | `developer-orgs.html` | 入驻审批（批准 / 驳回）、封禁 / 解封 | R: `tenant.developer_orgs.list` | `tenant.developer_orgs.approve`、`tenant.developer_orgs.suspend`、`tenant.developer_orgs.unsuspend` | US-ORG-03；AC-ORG-02/03/04/09 |
| 组织详情 | `developer-orgs_detail`（`/developer-orgs/detail/:org`） | `developer-orgs_detail.html` | 组织资料、成员、小程序、用量页签 | R: `tenant.developer_orgs.get` | 同上（`suspend`） | US-ORG-03；AC-ORG-09 |
| 小程序 | `apps` | `apps.html` | 本租户小程序，强制下架 / 恢复、封禁 / 解封 | R: `tenant.apps.list` | `tenant.apps.force_offline`、`tenant.apps.restore`、`tenant.apps.suspend`、`tenant.apps.unsuspend` | US-LST-02；AC-LST-02/03/05/06/08、AC-EUA-08 |
| 小程序详情 | `apps_detail`（`/apps/detail/:app`，`?tab=overview\|versions\|releases\|caps`） | `apps_detail.html` | 概览、版本、发布（示意）、能力 / scope 申请裁决 | R: `tenant.apps.get` | `tenant.apps.capabilities.decide`、`tenant.apps.force_offline`、`tenant.apps.suspend` | US-LST-02、US-APP-03（租户侧）；AC-LST-03 |
| 审核队列 | `reviews` | `reviews.html` | stage=tenant 待审版本，领取 / 释放，due_at 倒计时，自审拦截，最近已裁决 | R: `tenant.reviews.list` | `tenant.reviews.claim`、`tenant.reviews.release` | US-REV-02；AC-REV-01/05/06/07/13 |
| 审核工作台 | `reviews_detail`（`/reviews/detail/:id`） | `reviews_detail.html` | 版本信息、校验报告、包结构、能力差异、历史；模板 checklist；通过 / 驳回 | R: `tenant.reviews.get`、`tenant.review_templates.list`、`tenant.review_templates.get` | `tenant.reviews.claim`、`tenant.reviews.release`、`tenant.reviews.decide` | US-REV-02；AC-REV-05/06/07/08/09/10/11/12/13 |
| 审核模板 | `review-templates` | `review-templates.html` | checklist 模板增删改、设为默认 | R: `tenant.review_templates.list`、`tenant.review_templates.get` | `tenant.review_templates.create`、`tenant.review_templates.update`、`tenant.review_templates.delete` | US-REV-02；AC-REV-08 |
| 推荐位 | `featured` | `featured.html` | 按 slot（可选限定宿主）拖拽排序推荐小程序 | R: `tenant.featured.list` | `tenant.featured.set` | AC-LST-07 |
| 终端用户 | `users` | `users.html` | 终端用户列表，封禁 / 解封 | R: `tenant.users.list` | `tenant.users.ban`、`tenant.users.unban` | US-EUA-03；AC-EUA-06 |
| 用户详情 | `users_detail`（`/users/detail/:usr`） | `users_detail.html` | 授权记录、撤销授权 | R: `tenant.users.get`、`tenant.users.authorizations.list` | `tenant.users.authorizations.revoke`、`tenant.users.ban` | US-EUA-03；AC-EUA-04/06 |
| 租户内检索 | `search` | `search.html` | 小程序 / 组织 / 版本检索，3500 / 3501 | R: `tenant.search` | — | US-SRCH-02；AC-SRCH-03/04/05 |
| 统计 | `analytics` | `analytics.html` | 按宿主 / 小程序下钻，导出 CSV | R: `tenant.analytics.query` | `tenant.analytics.export` | US-ANA-02；AC-ANA-02/03/04/06 |
| 审计 | `audit` | `audit.html` | 本租户写操作、详情 JSON、导出 | R: `tenant.audit.list` | `tenant.audit.export` | US-AUD-01；AC-AUD-01/02/03/04 |
| 租户设置 | `settings`（`?tab=general\|review-mode\|locales\|branding\|domains\|auth-policy\|i18n\|notify`） | `settings.html` | 基本信息与注销申请、审核模式、语言、品牌、自定义域名（仅 Owner）、授权策略、词条覆盖、通知 | R: `tenant.settings.get`、`tenant.auth_policy.get`、`tenant.i18n_overrides.list` | `tenant.settings.update`、`tenant.auth_policy.update`、`tenant.domains.create`、`tenant.domains.verify`、`tenant.domains.delete`、`tenant.i18n_overrides.put`、`tenant.i18n_overrides.delete`、`tenant.tombstone.request`（§6.2 未分配，见 T-38） | US-SET-01/02/03、US-I18N-02；AC-SET-01/02/03/04/06、AC-EUA-05、AC-I18N-02 |
| 成员与角色 | `members` | `members.html` | 添加成员、改角色、移除 | R: `tenant.members.list` | `tenant.members.add`、`tenant.members.change_role`、`tenant.members.remove` | US-SET-04；AC-SET-05/06 |
| 配额用量 | `usage` | `usage.html` | 套餐配额进度条与等级开关 | R: `tenant.usage.get` | — | AC-TNT-06、AC-HOST-01、AC-ORG-04、AC-SET-04 |
| 403 / 404 / 500 | `403`、`404`、`500`（constant） | `403.html`、`404.html`、`500.html` | 错误页；`404.html?reason=domain` 为「域名未绑定租户」（1300，§10.4） | — | — | — |
| 站内信（全局组件） | —（顶栏 `GlobalInbox`） | 所有页面 | 铃铛 + 抽屉 | R: `tenant.inbox.list` | `tenant.inbox.mark_read` | AC-SET-07 |
| 退出登录（全局） | —（顶栏） | 所有页面 | 吊销会话后清本地 | — | `auth.logout` | — |

共 **24** 个产品页面（§6.2 的 21 个路由 + `403`/`404`/`500`），另有 `index.html` 原型入口。catalog 中 68 个 `tenant.*` 方法全部出现在上表或全局组件中；其中 `tenant.tombstone.request` 不在 §6.2 任何路由的按钮码里，原型放在 `settings` 的 general 页签（T-38）。

## 4. 关键交互

### 4.1 统一写操作流程（`Owl.act`）

```
点击写按钮（data-perm=方法 ID）
  → 前端门控 hasAuth(code)；不满足：危险动作禁用 + title「需要 X（当前 Y）」，其余隐藏
  → 附加条件：data-owner-only（仅 TenantOwner）、data-host-scope（TenantHostAdmin 只见本人宿主）、data-self（本人提交）
  → ① 填写 / 确认弹窗：表单（来自 <template>）、原因（必填项 ≥ 5 字 ≤ 500 字）、输入对象名二次确认
  → ② MFA step-up（只对 authn-authz §7 清单内的方法；元素可用 data-stepup 覆盖）：
       服务端返回 1104 MfaRequired + details.challenge_id → 弹 TOTP → 通过后 5 分钟内免验
  → ③ 结果：
       · code 0 → toast；需一次性密钥的动作（Host Key 签发 / 轮换）弹 SecretRevealModal（复制并勾选「我已保存」后才能关闭）
       · tenant.tombstone.request → 3902（HTTP 202）「已登记，待平台审批」
       · 错误：3901（保留输入 + 查看最新）/ 1103 / 1005（Retry-After 倒计时）/ 1003（可重试）/ 1001（字段回填）/ 3103 / 1304
```

租户面 step-up 清单（authn-authz §7）：`tenant.host_apps.keys.create/rotate/revoke`、`tenant.settings.update`（审核模式；原型对语言 / 品牌 / 通知的保存不要求）、`tenant.domains.*`、`tenant.members.change_role`。原型额外对 `tenant.auth_policy.update` 要求 step-up（假设，见 T-31）。

### 4.2 审核工作台（consoles §7.2，MVP1 唯一一级审核）

| 规则 | 码 | 原型表现 |
|---|---|---|
| 未领取不能裁决 | `3204 ReviewNotClaimed` | 未领取时右栏整体禁用并提示「先领取」；注入 3204 时转为「已被自动释放，请重新领取」 |
| 不能审核本人提交 | `3202 ReviewerConflict` | 队列中本人提交行「领取」禁用，title「不能审核本人提交（3202）」；工作台「本人提交」场景（实际不可触发，见 T-02） |
| 他人已领取 | `1103{reason:"claimed_by_other"}`（mp-review §5） | 显示领取人头像与 2h 自动释放倒计时；领取 / 裁决禁用；释放只对领取人本人或 TenantAdmin+ 可用 |
| 已裁决 | `3201 ReviewAlreadyDecided` | 刷新并转只读 |
| 开发者撤回 | review `withdrawn`；裁决返回 `3103` | 只读，提示 AC-REV-12 |
| checklist 必填未填 | `1001 InvalidParams` | 逐项标红，`details.fields = ["checklist.<key>"]` |
| 驳回原因 | `1001`（服务端） | 前端 5–500 字；5–9 字时模拟服务端按 10 字返回 1001（T-03） |
| 并发修订 | `3901 RevisionConflict` | 保留勾选与原因，「查看最新」后 `expected_revision` 变为最新值 |
| 超过 `due_at` | review `expired` | 倒计时标红；按 mp-review §7 需重新领取后裁决（T-10） |
| 通过的去向 | — | 未命中抽审 → 版本 `approved`；命中（`?sampled=1`）→「已转平台复核（抽审命中）」，并标注 MVP1 无平台复核（T-01） |
| 模板 | — | 默认模板（`is_default`）可切换；checklist 支持 bool / text / choice（T-05、T-06） |

### 4.3 其他交互

- **Host Key**：每（宿主, 环境）至多 1 把 active + 1 把 rotating；轮换后旧 key 显示 7 天自动吊销倒计时；签发、轮换、吊销都需 step-up；吊销需输入完整 host_key 二次确认。
- **TenantHostAdmin 范围**：程远只负责「星河 App」（`hst_01J3XA`），宿主列表与绑定队列只显示该宿主；直接打开其他宿主详情显示 1103（AC-HOST-07）。
- **成员**：TenantAdmin 不能授予 / 修改 / 移除 tenant_admin（按钮禁用，弹窗中 tenant_admin 选项禁用）；TenantOwner 行不可移除。
- **审核模式**：只有 TenantOwner 可改；选择 `tenant_only`（放宽）时模拟服务端 1001（AC-SET-01）。
- **品牌**：品牌页签实时计算主色与白字对比度，不达 4.5:1 时自动改用深色字并提示（AC-SET-02）。
- **推荐位**：拖拽或 ↑ / ↓ 排序；含非 listed 项保存时返回 1001（AC-LST-07）。
- **看板**：页内「原型：统计接口」可切到 3600（统计未开启）/ 3601（保留旧数据 + 重试）。
- **检索**：页内可切到 3500 / 3501。

## 5. 角色可见性矩阵

图例：**●** 菜单可见且可读写；**○** 菜单可见、只读；**◐** 菜单可见，但部分区块按读门控隐藏或部分按钮受附加条件限制；**—** 菜单不下发，直接访问显示 403。

| 路由 | TenantOwner | TenantAdmin | TenantReviewer | TenantHostAdmin | TenantAuditor |
|---|---|---|---|---|---|
| `home` | ● | ● | ◐（配额卡隐藏） | ◐（配额卡隐藏，待审卡不可点，T-48） | ◐（同左） |
| `host-apps` / `host-apps_detail` | ● | ● | — | ◐（只见本人宿主；登记 / 编辑 / 暂停不可见；Host Key、绑定、推送凭据可写） | — |
| `host-bindings` | ● | ● | — | ●（仅本人宿主） | — |
| `developer-orgs` / `developer-orgs_detail` | ● | ● | — | — | — |
| `apps` / `apps_detail` | ● | ● | — | — | — |
| `reviews` / `reviews_detail` | ● | ● | ◐（释放他人领取的单禁用；看不到「去裁决能力申请」，T-09） | — | — |
| `review-templates` | ● | ● | —（list / get 已授予，但只在工作台使用） | — | — |
| `featured`、`users` / `users_detail`、`usage` | ● | ● | — | — | — |
| `members` | ● | ◐（不能任免 / 移除 tenant_admin） | — | — | — |
| `settings` | ● | ◐（审核模式只读；无「自定义域名」页签；注销按钮禁用） | — | — | — |
| `search` | ● | ● | ◐（结果不可点击，T-24） | ◐（同左） | ◐（同左） |
| `analytics`、`audit` | ●（含导出） | ●（含导出） | ●（含导出，T-25） | ●（含导出） | ●（含导出） |

按钮级要点（permissions.json）：`tenant.host_apps.keys.*`、`tenant.host_bindings.*`、`tenant.host_apps.push_credentials.*` = Owner / Admin / HostAdmin；`tenant.reviews.*` = Owner / Admin / Reviewer；`tenant.domains.*`、`tenant.tombstone.request` = Owner；`tenant.analytics.export`、`tenant.audit.export`、`tenant.inbox.*` = 全部；其余写方法 = Owner / Admin。

## 6. 假设

1. **视觉**：沿用运营后台原型的 soybean-admin v2.3 + NaiveUI 风格示意（左侧菜单 + 顶栏），默认主色由租户品牌决定；只模拟 NDataTable / NModal / NDrawer / NTabs / NResult 等组件外观。
2. **布局注入**：侧栏、顶栏、原型控制条由 `assets/app.js` 在运行时注入；每个 HTML 文件只包含该路由的正文（`<main id="page">`）。
3. **示例租户与账号**：租户「星河零售」（`mp_tnt_01HZY8XK`，标准版，与运营原型一致）；Owner 陈启明 `chen.qm`、Admin 林夏 `lin.xia`、Reviewer 苏禾 `su.he`、HostAdmin 程远 `cheng.yuan`（只负责「星河 App」）、Auditor 许宁 `xu.ning`。全部为 `tenant_staff` 账号。
4. **默认品牌**：未选择时按「星河零售自定义域名」展示；`console.example.com` 下的品牌行为未定义（T-51）。
5. **详情页签**：按 consoles §6 用 `?tab=` 查询参数切换，不展开为子路由；页签读方法缺失时隐藏页签。
6. **原因必填**：强制下架、封禁（小程序 / 组织 / 宿主 / 终端用户）、驳回（绑定 / 入驻 / 审核）、注销按「必填」演示；catalog 中部分载荷为 `reason?` 或未定义（T-16、T-20、T-23）。
7. **step-up**：只对 authn-authz §7 列出的租户方法执行；`tenant.auth_policy.update` 额外执行（T-31）。
8. **注销申请返回 3902**：catalog 只写「生成 approval」，原型按高危动作惯例返回 3902（T-38）。
9. **语言切换**：只切换菜单、面包屑、顶栏文案以演示 `route.*` 词条；正文 `page.*` 未做三语。
10. **示例数据**：全部为虚构；时间按 2026-11 前后编排；ID 用 `mp_app_` / `mp_org_` / `hst_` / `hk_` / `rv_` / `mp_usr_` 等前缀示意。
11. **TOTP 错误**：输入 `000000` 模拟动态码错误；错误码未定义（T-46）。

## 7. 文档缺口与冲突

> 原型**不解决**以下问题，只在相关页面用黄色虚线框标注同一编号。T-01 与审核责任方决定直接相关，建议放进 `frontend-dev-plan.md` §5.1「MVP1 开工前必须裁决」。

| 编号 | 类型 | 问题 | 涉及文档 | 页面 |
|---|---|---|---|---|
| T-01 | 冲突 | MVP1 单级审核由租户承担（2026-11-02 用户决定），但 schema / 标准版默认 `review_mode = tenant_then_platform`、抽审 20%，基础版是 `platform_only`（架构 D）；抽审命中或 `platform_only` 的版本会进入 `platform_review`，而 MVP1 没有平台复核页面，版本将滞留。consoles §7.2 还要求通过后显示「已转平台复核」，设置页仍可选两种含平台审核的模式 | frontend-dev-plan §1.1 ↔ 架构 D / G、schema §3、state-machines §1、mp-review §3 / §5、consoles §7.2 | `reviews`、`reviews_detail`、`settings?tab=review-mode`、`index` |
| T-02 | 冲突 | 3202 自审拦截在租户面无法触发：提交人是 `developer` 账号，审核员是 `tenant_staff` 账号（`users.account_kind`，kind 必须与 aud 匹配），user id 永不相等；mp-review §5「审核员是该组织 active 成员时同样拒绝」也不可能成立 | consoles §7.2、state-machines §2、AC-REV-06 ↔ schema §1、mp-identity §3 | `reviews`、`reviews_detail` |
| T-03 | 冲突 | 驳回原因长度：consoles §7.2 为 ≥ 5 字 ≤ 500 字，mp-review §5 为 ≥ 10 字 | consoles §7.2 ↔ mp-review §5 | `reviews_detail` |
| T-04 | 冲突 | 审核队列默认排序：consoles §7.2 为 `created_at DESC`，mp-review §8 为 `due_at ASC` | consoles §7.2 ↔ mp-review §8 | `reviews` |
| T-05 | 冲突 | consoles §7.2 要求工作台「取 is_default 模板，可切换」；mp-review §4 在提审时已把默认模板复制为 `review.checklist` 快照并据此校验必填。切换后以哪份为准未定义 | consoles §7.2 ↔ mp-review §4 / §5 | `reviews_detail`、`review-templates` |
| T-06 | 冲突 | checklist 项类型：mp-review §6 为 `bool / text / choice`，consoles §7.2 只有 NCheckbox | consoles §7.2 ↔ mp-review §6 | `reviews_detail`、`review-templates` |
| T-07 | 缺口 | `tenant.reviews.get` 响应形状未定义；包结构、scan_report、能力差异、历史审核的数据来源未定义；`tenant.reviews.list` 只有 `state` / `stage` 参数，无法按小程序列历史 | catalog §4、consoles §7.2、mp-review §8 | `reviews_detail` |
| T-08 | 缺口 | 审核员不能下载或预览包：租户面没有 `tenant.versions.download` / 预览方法 | catalog §4 | `reviews_detail` |
| T-09 | 缺口 | 能力 / scope 申请与审核的关系：工作台展示能力差异，但 `tenant.apps.capabilities.decide` 只授予 Owner / Admin，TenantReviewer 无法处理；审核通过不批准能力（mp-review §5），是否要求先批未定义 | consoles §7.2 ↔ permissions.json、mp-review §5、state-machines §4 | `reviews_detail`、`apps_detail` |
| T-10 | 冲突 | 到期语义：AC-REV-13 与 state-machines §2 说「标记、状态不变、仍可裁决」；schema §7 与 mp-review §7 把 `review.state` 改为 `expired` 并要求重新 claim（expired → claimed）。已领取的单到期后算不算仍被领取、队列如何同时显示「已过期」与「领取人」未定义 | user-stories AC-REV-13、state-machines §2 ↔ schema §7、mp-review §5 / §7 | `reviews`、`reviews_detail` |
| T-11 | 缺口 | 他人已领取时返回 `1103 PermissionDenied{reason:"claimed_by_other"}`（mp-review §5），与真正的权限拒绝同码，错误码词典没有专用码；consoles §7.2 / AC-REV-07 只写「拒绝」 | mp-review §5 ↔ error-codes、consoles §7.2 | `reviews`、`reviews_detail` |
| T-12 | 冲突 | Host Key 吊销执行者：state-machines §6、authn-authz §1 写「Security 立即 revoked」，catalog / permissions.json 由 TenantAdmin / TenantHostAdmin 调用 `tenant.host_apps.keys.revoke` | state-machines §6、authn-authz §1 ↔ catalog §4、permissions.json | `host-apps_detail` |
| T-13 | 缺口 | `host_app_key.environment`（production / sandbox）存在，但 `tenant.host_apps.keys.create` 载荷未定义；已有 active key 时签发返回 `1304`（`quota.name='host_keys'`），用配额码表达「应改用轮换」 | schema §4、mp-identity §8 ↔ catalog §4 | `host-apps_detail` |
| T-14 | 缺口 | TenantHostAdmin 的宿主范围由 `host_app_admin` 表决定，但没有任何 API 维护该表 | schema §4、mp-identity §5 / §8 ↔ catalog §4 | `members`、`host-apps_detail` |
| T-15 | 冲突 | `tenant.host_apps.update`：permissions.json 条件要求 `expected_revision`，catalog `revisioned=false` 且载荷不含该字段 | permissions.json ↔ catalog.json | `host-apps` |
| T-16 | 缺口 | catalog 让宿主 create / update / suspend / unsuspend 共用载荷 `{name, platforms[], bundle_ids, user_source}`；mp-identity §8 的 suspend 带 `reason`，暂停原因是否必填未定义 | catalog §4 ↔ mp-identity §8 | `host-apps` |
| T-17 | 缺口 | 推送凭据只有 put / delete，没有 list / get，页面无法显示哪个 provider 已配置；put 载荷字段未定义 | catalog §4 | `host-apps_detail` |
| T-18 | 缺口 | 已批准的宿主绑定无法由租户撤销：mp-release §4 写「撤销（DELETE 或宿主 suspend）→ revoked」，catalog 无对应租户方法 | mp-release §4 ↔ catalog §4 | `host-bindings`、`host-apps_detail` |
| T-19 | 缺口 | `developer-orgs_detail` 的成员、小程序、用量页签没有读取方法（只有 `tenant.developer_orgs.get`）；实名资料中的资质文件没有下载方法 | consoles §6.2、架构 J ↔ catalog §4 | `developer-orgs_detail` |
| T-20 | 缺口 | 入驻驳回没有独立方法：catalog 只有 `tenant.developer_orgs.approve`（载荷空），mp-developer §5 才说明 `approve{decision, reason?}` 兼做驳回、驳回即 tombstoned；「自动审批入驻」放在 `notify_channels.auto_approve_orgs`，与字段语义不符 | catalog §4 ↔ mp-developer §5 | `developer-orgs`、`settings?tab=notify` |
| T-21 | 缺口 | `apps_detail` 的「版本、发布」页签在租户面没有读取方法（无 `tenant.versions.*`、`tenant.releases.list`），`tenant.apps.get` 是否内嵌未说明 | consoles §6.2 ↔ catalog §4 | `apps_detail` |
| T-22 | 缺口 | `tenant.apps.capabilities.decide{capabilities[], scopes[], decision}`：能否部分批准、驳回是否需要原因并通知开发者，未定义 | catalog §4、mp-miniapp | `apps_detail` |
| T-23 | 缺口 | `tenant.users.ban/unban` 载荷（原因、时长）未定义；`tenant.users.list/get` 返回字段、主标识（`mp_usr_` 还是 openid）、PII 展示规则未定义；撤销授权是否需要原因未定义 | catalog §4、authn-authz §8 | `users`、`users_detail` |
| T-24 | 冲突 | `tenant.search` 对全部租户角色开放，但结果跳转的 `apps_detail` / `developer-orgs_detail` 只对 Owner / Admin 开放（其余角色 403）；版本结果在租户面没有详情页 | catalog §4 / permissions.json ↔ consoles §6.2 | `search` |
| T-25 | 冲突 | 审计导出权限：架构 E 矩阵中 TenantAdmin 可导出、TenantReviewer 不可；catalog / permissions.json 的 `tenant.audit.export` 为全部租户角色 | 架构 E ↔ catalog §4、permissions.json | `audit` |
| T-26 | 缺口 | `tenant.audit.list` 的过滤参数与返回字段未定义；`audit_log` 无类别列（同运营原型 G-17） | catalog §4、authn-authz §8 | `audit` |
| T-27 | 缺口 | 导出（analytics / audit）返回异步任务，但没有任务列表 / 查询 / 下载方法，consoles 的 `ExportTaskDrawer` 无数据源 | consoles §6.2 ↔ catalog §4 | `analytics`、`audit` |
| T-28 | 缺口 | `tenant.analytics.query` 只有路径参数 `{metric}`：metric 取值、`group_by`、时间范围、按宿主 / 小程序过滤未定义（§7.5 却使用了这些参数） | catalog.json ↔ consoles §7.5 | `analytics`、`home` |
| T-29 | 缺口 | `tenant.dashboard.get`（「汇总」）与 `tenant.usage.get` 的响应形状未定义；「更新成功率」口径未定义 | catalog §4、consoles §7.5、mp-saas §4 | `home`、`usage` |
| T-30 | 冲突 | catalog 的 `tenant.settings.update` 载荷仍含 `auth_policy`；consoles §6.2 规定提交体不含 `auth_policy`，由 `tenant.auth_policy.update` 单独写 | catalog §4 ↔ consoles §6.2 | `settings` |
| T-31 | 冲突 | step-up 清单：authn-authz §7 写「`tenant.settings.update`（审核模式 / auth_policy）」，但 auth_policy 已拆为 `tenant.auth_policy.update` 且不在清单；`tenant.tombstone.request`（不可逆）与 `tenant.members.add/remove` 也不在清单 | authn-authz §7 ↔ catalog §4、consoles §6.2 | `settings`、`members` |
| T-32 | 冲突 | 字段名：catalog / consoles 为 `user_source_default`，schema / mp-saas §5 存为 `auth_policy.user_source` | catalog §4 ↔ schema §3、mp-saas §5 / §8a | `settings?tab=auth-policy` |
| T-33 | 缺口 | `settings` 的 general 页签内容未定义：`tenant.settings.update` 载荷没有任何基本信息字段，租户名称由谁修改不明 | consoles §6.2 ↔ catalog §4 | `settings?tab=general` |
| T-34 | 缺口 | 品牌 Logo：`branding.logo_file_id` 必须是本租户 `files.scope=platform` 的文件，但租户面没有文件上传方法；Logo 尺寸 / 格式未定义 | mp-saas §5 ↔ catalog §4 | `settings?tab=branding` |
| T-35 | 缺口 | 自定义域名没有 list / get 方法，域名表数据来源未定义；证书签发进度租户不可见；`auth_issuer` 需企业版的规则只在架构 D 节 | catalog §4、mp-saas §6 | `settings?tab=domains` |
| T-36 | 缺口 | 可禁用的 scope 来自 `scope_catalog.tenant_disableable`，租户面没有读取 scope 目录的方法 | mp-saas §5 ↔ catalog §4 | `settings?tab=auth-policy` |
| T-37 | 缺口 | 可覆盖的 i18n key 清单在 `platform_settings.i18n_keys`，租户面无读取方法，无法提供 key 选择器与平台默认文案 | mp-saas §8、consoles §9 ↔ catalog §4 | `settings?tab=i18n` |
| T-38 | 缺口 | `tenant.tombstone.request` 不在 §6.2 任何路由的按钮码中（CI `check-route-methods` 会失败）；返回形状（3902 还是 200）未定义；租户面没有审批读取 / 撤回方法，无法跟踪 | catalog §4、consoles §6.5 | `settings?tab=general` |
| T-39 | 缺口 | `notify_channels` 结构只在 mp-saas §5 出现，catalog 未定义；租户默认 webhook 事件目录来源未定义 | mp-saas §5 ↔ catalog §4 | `settings?tab=notify` |
| T-40 | 冲突 | 推荐位「可选限定宿主」：consoles §6.2 与 catalog 载荷有 `host_ref?`，但 `featured_slot` 主键为 `(tenant_id, slot)`，同一 slot 无法按宿主分别配置 | consoles §6.2、catalog §4 ↔ schema §3 | `featured` |
| T-41 | 缺口 | 推荐位 slot 目录（有哪些、谁创建、能否删除）未定义；mp-saas §8a 要求 `expected_revision`，catalog 中 `tenant.featured.set` 为 `revisioned=false` | mp-saas §8a ↔ catalog.json | `featured` |
| T-42 | 缺口 | `tenant.members.add` 载荷未定义（邮箱邀请还是已有账号）；邀请有效期、重发、撤销无方法；TenantOwner 转让无方法 | catalog §4、mp-identity §10、架构 E | `members` |
| T-43 | 冲突 | 架构 E 节把「套餐变更」列为 TenantOwner 职责，但租户面没有套餐变更或申请方法（D7 无自助升级） | 架构 E ↔ catalog §4、D7 | `usage` |
| T-44 | 缺口 | 租户 `login` 只有 `pwd-login / reset-pwd / totp`：Owner / Admin 强制 MFA 的首次 TOTP 登记、Owner 接受邀请激活租户（US-TNT-05、AC-TNT-04）、成员接受邀请设置口令都没有路由（开发者面有 `invites-accept`） | consoles §6.2 ↔ user-stories §1、authn-authz §7、mp-saas §7 | `login` |
| T-45 | 冲突 | pending 租户：AC-TNT-05 与 mp-identity §7 规定任何租户接口返回 1303（只豁免 Dev 面登录与邀请接受），consoles §2 把 1303 列入弹窗登出码；AC-TNT-04 却要求 Owner 完成 TOTP 登记后租户才 active | user-stories AC-TNT-04 / 05、mp-identity §7 ↔ consoles §2 | `login` |
| T-46 | 缺口 | TOTP 动态码错误的错误码未定义（1104 只表示需要 MFA）；`auth.password.reset` 载荷未定义（同开发者原型 D-09） | error-codes、catalog §2 | `login`、step-up 弹窗 |
| T-47 | 冲突 | consoles §2 的 `VITE_APP_TITLE` 为「MP Console」，与对外品牌 Owl 冲突 | consoles §2 ↔ 品牌约定 | `login`、`index` |
| T-48 | 冲突 | §7.5 要求「待审数（点击 → reviews）」，但 `reviews` 的 meta.roles 不含 TenantHostAdmin / TenantAuditor，二者能看到卡片却不能进入 | consoles §7.5 ↔ §6.2 | `home` |
| T-49 | 冲突 | 架构 J 节 Host Key 轮换端点为 `/host-apps/{id}:rotate-key`，catalog 为 `POST /host-apps/{host}/keys:rotate` | 架构 J ↔ catalog §4 | `host-apps_detail` |
| T-50 | 冲突 | 租户能否看到平台复核结论：catalog 的 `tenant.reviews.list` 带 `stage` 参数，mp-review §5 规定租户面只能看到 `stage=tenant` | catalog.json ↔ mp-review §5 | `reviews`、`reviews_detail` |
| T-51 | 缺口 | 共享域名 `console.example.com` 下登录如何确定租户：`auth.login` 无租户字段，而同一邮箱可在多个租户各有账号；该域名下也取不到租户品牌；自定义域名未绑定时员工如何找到入口未定义 | consoles §10、catalog §1 / §2、user-stories §1 | `login`、`404`、`index` |
| T-52 | 缺口 | 审核模板载荷未定义：如何设为默认、能否删除默认模板、`stage` 放在哪里（schema 无 stage 列）、平台模板由谁维护 | catalog §4、schema §7、mp-review §6 | `review-templates` |
| T-53 | 冲突 | `tenant.i18n_overrides.list` 在 permissions.json / catalog 中为全部租户角色，authn-authz §4 的 `tenant_auditor` 种子策略未列出 | permissions.json ↔ authn-authz §4 | `settings?tab=i18n` |
| T-54 | 冲突 | 租户恢复 `platform_offline` 的小程序：AC-LST-05 规定返回 1103，state-machines 前言规定状态守卫违例返回 3103 | user-stories AC-LST-05 ↔ state-machines 前言 / §3 | `apps` |

## 8. 已知局限

- 分页、搜索、筛选按钮只是静态示意；表格数据写在 HTML 里，不随筛选变化（审核队列「只看我领取的」与推荐位排序除外）。
- 写操作成功后，大部分页面只弹 toast，不改动表格行（审核队列的「释放」、工作台的领取 / 裁决、推荐位排序会更新界面）。
- 正文没有做三语，语言切换只影响菜单、面包屑与顶栏。
- 品牌切换在原型中是下拉选择；真实产品只按访问域名读取一次。
- 图表为静态 SVG，不随时间范围、宿主筛选变化。
- 「原型场景」「原型：统计接口」「原型：搜索接口」等黄色控件都不是产品功能，实现时删除。
