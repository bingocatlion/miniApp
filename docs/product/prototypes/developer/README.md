# Owl 开发者平台 · 交互原型说明

> 范围：开发者后台（`apps/developer`，aud `mp-dev`）全部路由的可点击静态原型。用户可见品牌统一为 **Owl**。
> 依据：`docs/mp-platform-架构与产品文档.source.md`（C、D、E、G、H、I、V、W、Z、P27）、`docs/detailed-design/frontend/consoles.md`（§5、§6.1、§6.5、§7.1、§7.3、§7.4、§9、§11、§12）、`docs/detailed-design/api/catalog.md`（§2、§3、§8b）、`docs/detailed-design/product/user-stories.md`、`docs/product/permissions.json`（catalogVersion `6bc8c742`）、`docs/detailed-design/_conventions/error-codes.md`、`docs/detailed-design/db/state-machines.md`、`docs/detailed-design/security/authn-authz.md` §4。
> 打开方式：用浏览器直接打开 `index.html`（`file://`）。无 CDN、无网络字体、无外链图片；图标与图表均为内联 SVG。

## 1. 文件结构

```text
developer/
  index.html                 站点地图（每页一句用途）
  README.md                  本文件
  assets/style.css           共享样式（soybean-admin / NaiveUI 风格）
  assets/app.js              交互：角色视角、状态切换、语言、弹窗 / 抽屉 / 页签、表单校验、模拟错误码、密钥一次性展示、MFA step-up
  login-*.html (5)           login 路由的 5 个子模块（pwd-login / register / reset-pwd / totp / verify-email）
  invites-accept.html        接受邀请
  home.html                  工作台
  orgs.html / orgs-detail.html
  apps.html / apps-create.html
  apps-detail-*.html (11)    apps_detail 的 11 个 ?tab= 页签，每个页签一个文件
  versions-upload.html / versions-detail.html
  search.html / account.html / docs.html
  403.html / 404.html / 500.html
```

共 **30 个 HTML 页面**（含 `index.html`）。路由与 consoles.md §6.1 一一对应。login 的 `:module` 和 apps_detail 的 `?tab=` 拆成多个文件，这样在 `file://` 下也能直接跳转。

## 2. 页面清单

读写列为 catalog 方法 ID：R = 页面读取用的 query，W = 页面上的 mutation。按钮码与方法 ID 相同（catalog 头部规则）。用户故事列中 US 为故事编号，AC 为验收条目编号。

| 页面 | 路由名 | 文件 | 用途 | 读/写 catalog 方法 ID | 按钮码 | 用户故事编号 |
|---|---|---|---|---|---|---|
| 登录·密码 | `login`（pwd-login） | login-pwd.html | 口令 + 图形验证码登录；1104 转 TOTP | W `auth.login` | `auth.login` | US-ORG-01、AC-SET-06 |
| 登录·注册 | `login`（register） | login-register.html | 注册开发者账号 | W `auth.register` | `auth.register` | US-ORG-01、AC-ORG-01 |
| 登录·找回密码 | `login`（reset-pwd） | login-reset-pwd.html | 重置密码（载荷是原型假设） | W `auth.password.reset` | `auth.password.reset` | — |
| 登录·两步验证 | `login`（totp） | login-totp.html | 用 challenge_id + TOTP 完成登录 | W `auth.login{totp}` | `auth.login` | AC-SET-06 |
| 登录·验证邮箱 | `login`（verify-email） | login-verify-email.html | 邮箱验证提示页 | W `auth.verify_email` | `auth.verify_email` | AC-ORG-01 |
| 接受邀请 | `invites-accept` | invites-accept.html | 凭令牌加入组织 | W `dev.invites.accept` | `dev.invites.accept` | US-ORG-04、AC-ORG-06、AC-ORG-07 |
| 工作台 | `home` | home.html | 我的组织、待办、启动趋势、配额卡 | R `auth.user_info`、`dev.orgs.list`、`dev.apps.list`、`dev.analytics.query`、`dev.usage.get`（配额卡） | — | US-ANA-01 |
| 组织列表 | `orgs` | orgs.html | 组织列表与创建 | R `dev.orgs.list`；W `dev.orgs.create` | `dev.orgs.create` | US-ORG-02、AC-ORG-02、AC-ORG-04 |
| 组织详情 | `orgs_detail` | orgs-detail.html | 页签：资料 / 成员 / 邀请 / 用量 | R `dev.orgs.get`、`dev.members.list`、`dev.usage.get`；W `dev.orgs.update`、`dev.orgs.transfer_ownership`、`dev.orgs.delete`、`dev.members.invite`、`dev.members.change_role`、`dev.members.remove` | 同 W 列 | US-ORG-04、US-ORG-05、AC-ORG-05、AC-ORG-08、AC-ORG-09、AC-ORG-10 |
| 小程序列表 | `apps` | apps.html | 当前组织的小程序，可按 state / listing 筛选 | R `dev.apps.list` | `dev.apps.create`、`dev.versions.upload` | US-APP-01 |
| 登记小程序 | `apps_create` | apps-create.html | 登记小程序，一次性展示 AppSecret | W `dev.apps.create` | `dev.apps.create` | US-APP-01、AC-APP-01、AC-APP-02、AC-APP-03、AC-ORG-03 |
| 详情·概览 | `apps_detail?tab=overview` | apps-detail-overview.html | 基本信息、能力 / scope 申请、删除 | R `dev.apps.get`；W `dev.apps.update`、`dev.apps.capabilities.request`、`dev.apps.delete` | 同 W 列 | US-APP-03、AC-APP-06、AC-APP-07 |
| 详情·版本 | `apps_detail?tab=versions` | apps-detail-versions.html | 版本列表、提交审核、下载、状态机图 | R `dev.versions.list`；W `dev.versions.submit_review`、`dev.versions.download` | `dev.versions.upload`、`dev.versions.submit_review`、`dev.versions.download`、`dev.releases.rollout` | US-REV-01、AC-REV-01～04 |
| 详情·审核 | `apps_detail?tab=reviews` | apps-detail-reviews.html | 两级审核时间线、驳回原因、撤回 | R `dev.reviews.get`；W `dev.versions.withdraw` | `dev.versions.withdraw` | US-REV-04、AC-REV-09、AC-REV-10、AC-REV-12 |
| 详情·发布 | `apps_detail?tab=releases` | apps-detail-releases.html | 发布面板（§7.3）：发布、调比例、回滚、上下架、历史 | R `dev.releases.list`；W `dev.releases.create`、`dev.releases.rollout`、`dev.releases.rollback`、`dev.apps.delist`、`dev.apps.relist` | 同 W 列 | US-REL-01～03、AC-REL-01～04、AC-REL-07～10、US-LST-01、AC-LST-01、AC-LST-02 |
| 详情·宿主绑定 | `apps_detail?tab=host-bindings` | apps-detail-host-bindings.html | 申请上架到宿主 App，查看批准状态 | R `dev.apps.host_bindings.list`；W `dev.apps.host_bindings.request` | `dev.apps.host_bindings.request` | AC-REL-02 |
| 详情·凭证与服务器 | `apps_detail?tab=credentials` | apps-detail-credentials.html | OAuth 客户端（§7.4）、AppSecret、client_secret、域名 / IP 白名单、Webhook 配置 | R `dev.oauth_client.get`；W `dev.oauth_client.update`、`dev.oauth_client.secret.rotate`、`dev.oauth_client.webhook.test`、`dev.apps.secret.rotate`、`dev.apps.capabilities.request` | 同 W 列 | US-APP-02、AC-APP-05、US-OAC-01～03、AC-OAC-01～04 |
| 详情·Webhook | `apps_detail?tab=webhooks` | apps-detail-webhooks.html | 投递记录、重投、测试 ping | R `dev.webhooks.deliveries.list`；W `dev.webhooks.deliveries.redeliver`、`dev.oauth_client.webhook.test` | 同 W 列 | US-OAC-03、AC-OAC-05、AC-OAC-06 |
| 详情·授权用户 | `apps_detail?tab=authorizations` | apps-detail-authorizations.html | 授权数、scope 分布、按 openid 查询 | R `dev.authorizations.stats`、`dev.authorizations.list` | — | 架构 I 节「授权与用户」（无单独故事） |
| 详情·统计 | `apps_detail?tab=analytics` | apps-detail-analytics.html | DAU / MAU / 启动 / 更新漏斗 / 版本分布 | R `dev.analytics.query` | — | US-ANA-01、AC-ANA-02、AC-ANA-04 |
| 详情·文件 | `apps_detail?tab=files` | apps-detail-files.html | 用户文件元数据、删除、文件配额 | R `dev.files.list`；W `dev.files.delete` | `dev.files.delete` | US-CAP-02、AC-CAP-04、AC-CAP-06 |
| 详情·多语言 | `apps_detail?tab=i18n` | apps-detail-i18n.html | 各语言的名称与简介 | R `dev.apps.get`；W `dev.apps.i18n.put` | `dev.apps.i18n.put` | AC-APP-04、AC-I18N-04 |
| 上传版本 | `versions_upload` | versions-upload.html | §7.1：预检、单请求或分片、续传 | R `dev.usage.get`（Admin+，取包上限）；W `dev.versions.upload`、`dev.versions.upload_sessions.create`、`…complete`、`…abort` | 同 W 列 | US-VER-01、AC-VER-01～07、AC-VER-09、AC-VER-10 |
| 版本详情 | `versions_detail` | versions-detail.html | 校验报告、包结构、两级审核；可切换版本状态演示 | R `dev.versions.get`、`dev.reviews.get`；W `dev.versions.submit_review`、`dev.versions.withdraw`、`dev.versions.download` | 同 W 列 | US-VER-02、US-VER-03、US-REV-01、AC-VER-02、AC-VER-08 |
| 搜索 | `search` | search.html | 检索本组织的小程序和版本 | R `dev.search` | — | US-SRCH-02、AC-SRCH-02～05 |
| 账号 | `account` | account.html | 资料、修改密码、MFA、语言 | R `auth.user_info`；W `auth.password.change`、`auth.mfa.enroll`、`auth.mfa.verify`、`auth.mfa.disable` | 同 W 列 | US-I18N-01 |
| 文档中心 | `docs` | docs.html | iframe 内嵌开发者文档（本原型用占位内容） | — | — | — |
| 403 / 404 / 500 | `403`、`404`、`500` | 403.html、404.html、500.html | 内置错误页 | — | — | — |
| 站内信（顶栏抽屉，每页都有） | 组件 `GlobalInbox` | 每个 base 布局页 | 未读列表、单条已读、全部已读 | R `dev.inbox.list`；W `dev.inbox.mark_read` | `dev.inbox.mark_read` | AC-SET-07 |

## 3. 关键交互与状态机

### 3.1 全局

- 布局沿用 soybean 风格：左侧菜单（工作台、组织、小程序、搜索、文档中心、账号），顶栏依次为面包屑、组织切换器、套餐标签、语言、站内信铃铛、用户与角色、退出。宽度 < 860 px 时侧栏收进汉堡菜单，详情页签换成下拉选择，表格横向滚动，发布面板只保留数字输入（§12）。
- 组织切换器的选项来自 `auth.user_info.orgs[]`，切换时按该组织的 `my_role` 同步「角色视角」，并提示列表数据失效（useOrgStore）。
- 原型控制台在右下角，不属于产品 UI，有两项：
  - **角色视角**：owner / admin / editor / viewer。
  - **状态切换**：loading、empty、no-results、error（可重试，1003 / 3501 / 3601，保留旧数据并标 stale）、error（不可重试 4xx）、403（1103）、404（1002 / 3000 / 3104）、conflict（3901，含「查看最新」）、quota（1304，显示 `details.quota`）、rate-limited（1005，倒计时期间禁用按钮）、offline（顶部横幅，禁用全部 mutation）。
- 语言切换（§9）提供 zh-CN / en-US / ja-JP。原型只切换菜单和顶栏词条，并设置 `<html lang>`。
- 表单：先做前端校验（必填、长度、semver、别名正则、https、CIDR、域名、JWKS JSON）。每个表单下方有「模拟服务端响应」按钮，按 `error-codes.md` 渲染 `码 + 名 + error_key + request_id`；1001 会把错误回填到 `details.fields[]` 对应的字段。
- SecretRevealModal：用于登记小程序后的 `app_secret`、轮换 AppSecret、轮换 client_secret。点遮罩或按 Esc 不能关闭，复制并勾选「我已保存」后才能关闭。
- MFA step-up：轮换密钥和转让所有权前会弹出 TOTP 验证（authn-authz 敏感动作清单，1104）。

### 3.2 版本状态机（G 节 + SM§1）

`uploaded → validating → dev | invalid`；`dev →（提交审核）tenant_review | platform_review（platform_only）`；`tenant_review → rejected | approved | platform_review（抽审命中，或 platform_sample_ratio=100）`；`platform_review → approved | rejected`；`approved →（ratio<100）gray | （ratio=100）online`；`gray →（全量）online | rolled_back`；`online → superseded | rolled_back | offline`；`offline →（relist / restore）online`；`*_review →（撤回）dev`。`rejected` 是终态，修改后要上传新版本。每次发布或回滚都会铸造新的 `version_code`。

- 版本页签内嵌状态机 SVG。在 versions-detail.html 右上角切换「演示版本状态」，页面会按状态显示对应的横幅和操作：校验中轮询提示、invalid 的 violations 与重新上传、dev 的提交审核、审核中的撤回、approved 的去发布、rejected 的驳回原因。
- 审核单状态（SM§2）：pending / claimed / approved / rejected / withdrawn / expired，在审核页签的记录表中展示。
- 两级审核：审核页签用时间线展示「提交 → 租户领取 → 租户裁决 → 是否抽审 → 平台复核」，示例分别是租户驳回（2.2.0）和抽审命中后平台复核通过（2.2.1）。

### 3.3 版本上传（§7.1）

- 「模拟包」下拉提供 6 种情况：合法 8.2 MB、合法 28.4 MB、缺少 `main/logic.js`、appid 不一致、46 MB 超上限、非 zip。选择后展示 JSZip 预检的 5 项结果，预检失败时禁用「开始上传」。
- 路径按包大小选择：≤ 20 MB 走 `dev.versions.upload`，显示百分比与速率；> 20 MB 走 `upload_sessions.create`，然后 PUT 各片，最后 `complete`。分片视图展示 part_size 5 MB、并发 3、失败片退避重试 3 次。
- 续传横幅：24 小时内存在未完成的会话时显示，要求重新选择同一文件并比对 sha256，也可以选择 `abort`。
- 可模拟的错误码：3100、3101、3102、3105、1304、1603、3001、1001。

### 3.4 发布面板（§7.3）

- 概要条：stable 槽、candidate 槽、listing、revision。
- 发布弹窗：只列出 `approved` 版本；滑块 0–100、步长 5，与数字输入联动，刻度 10 / 50 / 100。ratio=100 时提示「全量：旧 stable 将被替代」，按钮文字变为「全量发布」。提交时带 `expected_revision`。模拟 3300 时会列出 `details.gates[]`，每项可跳转：host_binding → 宿主绑定页签，capabilities_approved → 凭证页签，quota → 用量。
- 调整比例：滑块最小值等于当前比例，低于当前值时提示 3303。值为 100 时按钮文字为「全量」。
- 回滚：ConfirmReasonDialog 内选择目标版本（默认上一个 superseded stable），提示「将铸造新 version_code」，需输入小程序名称二次确认。
- 上下架：原因必填。`tenant_offline` / `platform_offline` 时「重新上架」按钮禁用，并显示下架方和 `listing_reason`。
- 历史：release_event 时间线，包含 created、rollout、rolled_back、superseded、delisted。

### 3.5 OAuth 客户端（§7.4）

- 环境切换 sandbox / production，两套环境的配置和 secret 相互独立。
- AppSecret 与 client_secret 只显示掩码，轮换流程为 step-up → SecretRevealModal。
- `token_endpoint_auth_method`：标准版下 `private_key_jwt` 选项禁用。`jwks` 校验 kty 和 kid。`redirect_uris[]` 是动态列表，接受 https 或自定义 scheme。
- `allowed_domains` 分 request / upload / download / socket 四组标签输入，拒绝裸 `*`，允许 `*.example.com`。`ip_allowlist[]` 按 CIDR 校验。
- Webhook：`webhook_url` 必须是 https，事件目录取 `open.authorizations.webhook_events`。「测试」后显示结果卡片：HTTP 状态、耗时、`X-MP-Signature` 示例。

## 4. 角色可见性矩阵

规则来自 consoles.md §5.2 和 §6：
- 能进入页面就能「查看」，查看类按钮不做门控。
- mutation 默认 `v-if`，无权限时隐藏。
- 危险动作（删除、吊销、回滚、轮换密钥）**禁用但不隐藏**，鼠标悬停显示「需要 X（当前 Y）」。
- 读方法不在 `buttons[]` 中的页签或卡片直接隐藏；直接访问对应 URL 时显示 403。

表中「✓」为可用，「隐」为隐藏，「禁」为禁用但可见。

| 区块 / 按钮（方法 ID） | owner | admin | editor | viewer |
|---|---|---|---|---|
| 页签 概览 / 版本 / 审核 / 发布 / 统计 / 多语言（Viewer+ 读） | ✓ | ✓ | ✓ | ✓ |
| 页签 宿主绑定 / 凭证 / Webhook / 授权用户 / 文件（Admin+ 读） | ✓ | ✓ | 隐（直达 403） | 隐（直达 403） |
| 组织详情 成员 / 邀请 / 用量 页签；工作台配额卡（`dev.members.list`、`dev.usage.get`） | ✓ | ✓ | 隐 | 隐 |
| 创建组织 `dev.orgs.create`、接受邀请 `dev.invites.accept`、站内信 | ✓ | ✓ | ✓ | ✓ |
| 编辑组织 `dev.orgs.update` | ✓ | ✓ | 隐 | 隐 |
| 转让所有权 `dev.orgs.transfer_ownership` | ✓ | 隐 | 隐 | 隐 |
| 删除组织 `dev.orgs.delete` | ✓ | 禁 | 禁 | 禁 |
| 邀请 / 改角色 `dev.members.invite` / `change_role`（授 admin 仅 Owner） | ✓（含 admin） | ✓（admin 选项禁用） | 隐 | 隐 |
| 移除成员 `dev.members.remove` | ✓ | ✓ | 禁 | 禁 |
| 登记 / 编辑小程序、多语言、申请能力 `dev.apps.create/update/i18n.put/capabilities.request` | ✓ | ✓ | ✓ | 隐 |
| 删除小程序 `dev.apps.delete` | ✓ | 禁 | 禁 | 禁 |
| 上传版本 / 分片会话 / 提交审核 / 撤回 / 下载 `dev.versions.*` | ✓ | ✓ | ✓（撤回仅限本人提交的版本） | 隐 |
| 发布 `dev.releases.create`（发布面板） | ✓ | ✓ | 禁（AC-REL-10，见差异 #4） | 禁 |
| 发布（详情头部快捷按钮，`data-gate=hide`） | ✓ | ✓ | 隐 | 隐 |
| 调整比例 `dev.releases.rollout`、下架 / 上架 `dev.apps.delist/relist` | ✓ | ✓ | 隐 | 隐 |
| 回滚 `dev.releases.rollback` | ✓ | ✓ | 禁 | 禁 |
| 轮换 AppSecret / client_secret `dev.apps.secret.rotate`、`dev.oauth_client.secret.rotate` | ✓ | ✓ | 禁（页签已隐藏） | 禁（页签已隐藏） |
| 保存 OAuth 配置 / 测试 Webhook / 重投 `dev.oauth_client.update`、`webhook.test`、`deliveries.redeliver` | ✓ | ✓ | 隐 | 隐 |
| 申请宿主绑定 `dev.apps.host_bindings.request` | ✓ | ✓ | 隐 | 隐 |
| 删除文件 `dev.files.delete` | ✓ | ✓ | 禁（页签已隐藏） | 禁（页签已隐藏） |
| 账号：改密 / MFA `auth.*` | ✓ | ✓ | ✓ | ✓ |

## 5. 假设（文档未写明的部分）

1. **视觉**：文档只规定了组件，没有视觉稿。原型采用 soybean-admin v2.3 默认风格：主色 `#646cff`、左侧菜单 224 px、顶栏 56 px、卡片阴影。字体用系统中文字体栈，图标为自绘内联 SVG。
2. **组织切换器的位置**：放在顶栏。§8 只定义了 `useOrgStore`，没有规定 UI 位置。顶栏的套餐标签也是原型假设。
3. **登录子模块**：每个子模块单独一个文件，路由仍为 `login/:module`。
4. **示例数据**：租户「云途出行」「明川银行」，组织「星河科技工作室」等，小程序「城市公交」等，全部虚构。
5. **字段长度**：名称 ≤ 30、简介 ≤ 200、组织名 ≤ 64、密码 8–64 位且含字母与数字，均为原型假设。release_notes ≤ 2000 和驳回原因 5–500 字来自文档。
6. **找回密码**：采用「邮箱 → 邮件验证码 → 新密码」流程，catalog 未定义载荷。
7. **注册与验证邮件**：「重新发送验证邮件」按钮和「接受协议」复选框为原型补充。
8. **能力与 scope 申请入口**：放在概览页签，原因见差异 #2。
9. **邀请邮箱与账号不一致**：用 1103 表示（permissions.json 只写了条件，没有指定错误码）。
10. **MFA 关闭**：假设 Owner / Admin 不可关闭，Editor / Viewer 可关闭，关闭需输入 TOTP。
11. **工作台卡片**：统计卡与启动趋势图的数据来源假设为 `dev.apps.list` + `dev.analytics.query` 的聚合，catalog 没有工作台汇总接口。
12. **配额展示**：用量页签展示的是租户套餐配额（架构 D 节维度），`dev.usage.get` 的返回字段未定义。
13. **文档中心**：iframe 用静态占位内容代替，避免 `file://` 加载外部地址。

## 6. 源文档中的缺口与冲突（未自行裁决，需契约负责人确认）

1. **任务范围与路由树不一致**：consoles.md §6.1 没有独立的「通知」「审计」「能力」「搜索设置」页面或页签。开发者面 catalog 没有 `dev.audit.*` 方法，也没有搜索设置方法。站内信只是顶栏 `GlobalInbox` 抽屉。原型按路由树实现，没有新增这些页面。
2. **能力申请入口与权限错位**：`dev.apps.capabilities.request` 的权限是 Editor+（permissions.json、AC-APP-06），但 §7.4 把「申请新 scope」放在 credentials 页签，而该页签只对 Admin+ 显示，Editor 在 UI 中没有入口。原型在概览页签补了入口并做了标注。
3. **Webhook 内容在两个页签重叠**：§6.1 有独立的 `webhooks` 页签，§7.4 又把 Webhook 配置、测试和投递记录（含重投）全部放在 credentials 页签。原型的处理：配置和测试放在 credentials，投递记录、重投和测试放在 webhooks。
4. **发布按钮是隐藏还是禁用**：AC-REL-10 要求「DeveloperEditor 发布按钮禁用」；§5.2 规定只有删除、吊销、封禁、强制下架、回滚、轮换密钥是「禁用不隐藏」，其余用 `v-if`，按此发布按钮应隐藏。原型两种都展示了：发布面板内禁用，详情头部的快捷按钮隐藏。待定。
5. **上传后的初始状态有三种写法**：架构 G 节状态图为 `uploaded → 校验? → dev/invalid`，没有 `validating`；H 节时序写上传响应「状态 dev」；catalog、§7.1、SM§1 和 AC-VER-01 都是响应 `state:'validating'`。原型按 `validating` 实现。
6. **缺少邀请列表和撤销接口**：`orgs_detail` 有「邀请」页签，但 catalog 只有 `dev.members.invite` 和 `dev.invites.accept`，没有 `dev.invites.list` 或撤销方法。页签内的「待接受的邀请」表格只是示意。
7. **创建组织时 `tenant_ref` 无来源**：`dev.orgs.create` 需要 `tenant_ref`，但开发者面没有「可申请的租户列表」接口。`auth.register.tenant_invite?` 与 `tenant_ref` 的关系也没有说明。
8. **申请宿主绑定时 `host_ref` 无来源**：`dev.apps.host_bindings.request{host_ref}` 需要宿主标识，开发者面没有宿主列表查询方法（`tenant.host_apps.list` 只在租户面）。统计页按宿主分组时，宿主名称也没有来源。
9. **`auth.password.reset` 载荷未定义**：catalog §2 中该行为空。「重新发送验证邮件」也没有对应接口。
10. **账号资料和语言偏好不能修改**：§6.1 的 account 页包含「资料、语言」，但 catalog 没有更新显示名或 `locale` 的方法，语言只能在本地切换。
11. **`dev.usage.get` 返回结构未定义，归属层级也不清楚**：配额定义在租户套餐（`tenant_plan`）上，组织用量页应展示租户配额还是组织自身占用，文档没有说明。
12. **`orgs_create` 路由不存在**：§4 写「`orgs[]` 为空时路由到 `orgs_create` 引导页」，但 §6.1 路由树没有这个 key，创建组织在 `orgs` 页内完成。原型用工作台空状态加 `orgs` 页的创建弹窗代替。
13. **`verify-email` 的路由形态有两种**：§5.1 把它列为独立常量路由，§6.1 却是 `login` 的子模块 `/login/verify-email`。
14. **架构 I 节与 catalog 不一致**：
    - I 节「审核」有「补充材料」功能，catalog 没有对应方法。
    - I 节「服务器对接」列出 `/domains`、`/scopes`、`/webhooks` 端点，catalog 把它们合并进了 `oauth-client`。
15. **灰度比例的取值范围不一致**：US-REL-01 写 1–99% 灰度；§7.3 的滑块是 0–100、步长 5，1% 只能靠数字输入设置；`ratio=0` 能否发布没有定义；3303 的文案是「0–100 整数」。
16. **最小权限表漏项**：authn-authz §4 `developer_editor` 的最小权限中没有 `dev.versions.upload_sessions.*`，而 permissions.json 中这些方法是 DevEditorPlus。
17. **`dev.versions.download` 的门控方式混用**：它在 permissions.json 中是 query（Editor+），却出现在 §6.1 的按钮码列。读门控规则是「隐藏区块」，按钮门控是「v-if」，原型按隐藏处理。
18. **撤回条件在前端无法判断**：撤回要求「提交人本人或 Admin+」，前端需要 `submitted_by` 字段，但 catalog 没有列出 `dev.versions.get` 的返回字段。
19. **多语言缺少读取和删除接口**：没有 `dev.apps.i18n.get` 或 `delete`，读取是否依赖 `dev.apps.get` 返回 i18n 字段也未说明。
20. **删除组织守卫的错误码不一致**：AC-ORG-08 规定返回 1001（`details.reason=org_has_apps`），而 state-machines 前言规定守卫违例返回 3103 或对象对应码。
21. **MFA 规则不完整**：catalog 只写了「Owner/Admin/运营强制」。Editor / Viewer 能否关闭 MFA，以及成员角色升降级后的 MFA 要求，都没有定义。
22. **字段约束缺失**：小程序名称、简介、组织名的长度上限，以及注册密码的强度规则，都没有定义。

## 7. 未完成或限制

- 页面正文只有简体中文。语言切换只演示菜单和顶栏的 en-US / ja-JP 词条，没有提供完整的三语词典。
- 状态切换是通用实现：在每页的 `data-state-region` 区域渲染统一的状态组件，各页空状态的主动作已按页面配置。
- 图表是静态 SVG，没有交互；JSZip 预检和分片上传进度是模拟的。
- 原型 HTML 由临时生成脚本输出（不在本目录内）。如需修改，可以直接编辑 HTML；共享样式和交互在 `assets/` 中维护。
