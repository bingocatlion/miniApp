# Spec Delta

## Purpose

定义 Owl 租户管理后台（`apps/tenant`，aud `mp-tenant`）业务页面的可观察行为：宿主与 Host Key、上架绑定审批、开发者组织审批、审核队列与审核工作台、审核模板、小程序管控、成员与设置，以及租户品牌、角色门控与错误处理。

## ADDED Requirements

### Requirement: 品牌化登录页
租户登录页 MUST 使用 `public.tenant_branding.get` 返回的 Logo、名称与主色渲染，语言切换器只列品牌 `locales[]` 中的语言。没有租户品牌时（默认品牌）页面标题与 Logo MUST 显示 Owl，SHALL NOT 出现 `MP Console` 或 `MP` 字样。登录成功后进入 `auth.user_info.home_path`。

#### Scenario: 自定义域名登录
- **WHEN** 用户访问已绑定租户「星河零售」的自定义域名登录页
- **THEN** 页面显示星河零售的 Logo、名称与主色，浏览器标题为星河零售

#### Scenario: 默认品牌
- **WHEN** 品牌接口 3 次失败后显示默认品牌
- **THEN** 登录页标题与 Logo 为 Owl，并显示品牌加载失败的警告条

### Requirement: 路由角色与直接访问
租户后台菜单 MUST 只包含 `auth.menu` 下发的路由；`meta.roles` 不含当前角色的路由被直接访问时 SHALL 显示 403 页并说明所需角色。MVP1 路由与角色：`reviews` / `reviews_detail` 为 TenantOwner、TenantAdmin、TenantReviewer；`host-apps*`、`host-bindings` 为 TenantOwner、TenantAdmin、TenantHostAdmin；`developer-orgs`、`apps*`、`review-templates`、`members`、`settings` 为 TenantOwner、TenantAdmin。

#### Scenario: 审核员访问成员页
- **WHEN** TenantReviewer 在地址栏输入 `/members`
- **THEN** 显示 403 页，说明需要 TenantOwner 或 TenantAdmin，且无 `tenant.members.list` 请求

#### Scenario: 宿主管理员菜单
- **WHEN** TenantHostAdmin 登录
- **THEN** 侧栏只显示首页、宿主 App、上架绑定，不显示审核队列与开发者组织

### Requirement: 首页待办卡片
基础版首页 `home` MUST 显示待审核、待批绑定、待批组织三张待办卡片，每张显示对应待办数量并链接到 `reviews`、`host-bindings`、`developer-orgs`。卡片对应的读方法（`tenant.reviews.list`、`tenant.host_bindings.list`、`tenant.developer_orgs.list`）不在当前角色 `buttons[]` 中时 SHALL 隐藏该卡片，使用户看不到无法进入的入口。

#### Scenario: 审核员首页
- **WHEN** TenantReviewer 打开首页
- **THEN** 只显示「待审核」卡片，点击进入 `/reviews`

#### Scenario: 宿主管理员首页
- **WHEN** TenantHostAdmin 打开首页
- **THEN** 显示「待批绑定」卡片，不显示「待审核」「待批组织」卡片

### Requirement: 宿主 App 列表与登记
`host-apps` 页 MUST 以 `tenant.host_apps.list` 列出宿主；TenantHostAdmin 只能看到被授予的宿主，其他宿主详情直接访问返回 `1103` 时 SHALL 显示 403 状态（AC-HOST-07）。登记、编辑、暂停 / 恢复按钮只对 TenantOwner、TenantAdmin 显示；登记超出 `max_host_apps` 返回 `1304` 时 MUST 显示配额状态（AC-HOST-01）。

#### Scenario: 宿主管理员只见本人宿主
- **WHEN** 只被授予「星河 App」的 TenantHostAdmin 打开宿主列表
- **THEN** 列表只有「星河 App」一行，不显示「登记宿主」「编辑」「暂停」按钮

#### Scenario: 宿主数量超限
- **WHEN** TenantAdmin 登记宿主，`tenant.host_apps.create` 返回 `1304`
- **THEN** 弹窗内显示 `details.quota` 的名称、上限、已用，表单输入保留

### Requirement: Host Key 签发与一次性展示
`host-apps_detail?tab=keys` MUST 以 `tenant.host_apps.keys.list` 展示 Key 的状态与创建时间，任何列表都 SHALL NOT 显示 secret。签发调用 `tenant.host_apps.keys.create`，先完成 MFA step-up（`1104` → TOTP），成功后以 SecretRevealModal 一次性展示 `host_key` 与 `secret`，复制并勾选「我已保存」后才能关闭（AC-HOST-02）。

#### Scenario: 签发 Key
- **WHEN** TenantAdmin 点击「签发 Key」，服务端返回 `1104`，用户输入正确 TOTP
- **THEN** 重新提交成功后弹出 SecretRevealModal；关闭后 Key 列表新增一行，只显示 `host_key` 与掩码

#### Scenario: 关闭密钥弹窗
- **WHEN** SecretRevealModal 打开时用户按 Esc 或点击遮罩
- **THEN** 弹窗不关闭

### Requirement: Host Key 轮换与吊销
轮换调用 `tenant.host_apps.keys.rotate`，需 step-up，成功后新 Key 一次性展示，旧 Key 显示 `rotating` 与 7 天自动吊销倒计时（AC-HOST-03）。吊销调用 `tenant.host_apps.keys.revoke`，需 step-up，并要求输入完整 `host_key` 二次确认；吊销为危险动作，无权限时 MUST 禁用不隐藏并提示所需角色。

#### Scenario: 轮换后旧 Key 过渡
- **WHEN** 对 active Key 执行轮换成功
- **THEN** 新 Key 状态为 active，旧 Key 状态为 `labels.host_key_state.rotating` 并显示剩余天数倒计时

#### Scenario: 吊销确认
- **WHEN** 用户在吊销对话框输入的 `host_key` 与目标不一致
- **THEN** 「吊销」确认按钮保持禁用，不发出请求

### Requirement: 上架绑定审批
`host-bindings` 页与 `host-apps_detail?tab=bindings` MUST 以 `tenant.host_bindings.list` 展示绑定申请，可按状态与宿主筛选，默认显示 `requested`。批准与驳回调用 `tenant.host_bindings.decide`，驳回 SHALL 通过原因对话框提交原因。TenantHostAdmin 只看到并只能处理本人宿主的申请；批准后该绑定变为 `approved`，开发者发布门禁 `host_binding` 通过（AC-HOST-06）。

#### Scenario: 批准绑定
- **WHEN** TenantHostAdmin 对本人宿主的 `requested` 申请点击「批准」
- **THEN** 该行状态变为 `approved` 并从默认的待批准视图中移除

#### Scenario: 驳回绑定
- **WHEN** TenantAdmin 点击「驳回」并在对话框中填写原因提交
- **THEN** 调用 `tenant.host_bindings.decide` 带 `decision=reject` 与原因，该行状态变为 `rejected`

### Requirement: 开发者组织入驻审批
`developer-orgs` 页 MUST 以 `tenant.developer_orgs.list` 列出组织并可按状态筛选，`pending` 组织提供「批准」（`tenant.developer_orgs.approve`）。租户 `max_orgs` 已满返回 `1304` 时 SHALL 显示配额状态（AC-ORG-04）。封禁（`tenant.developer_orgs.suspend`）为危险动作，需在确认对话框中确认，对无权角色禁用不隐藏；`suspended` 组织提供「解封」。

#### Scenario: 批准入驻
- **WHEN** TenantAdmin 批准一个 `pending` 组织
- **THEN** 该组织状态变为 `active`，开发者随后可在该组织下登记小程序

#### Scenario: 组织数量已满
- **WHEN** 批准时 `tenant.developer_orgs.approve` 返回 `1304`
- **THEN** 显示配额状态，组织仍为 `pending`

### Requirement: 审核队列
`reviews` 页 MUST 以 `tenant.reviews.list` 展示 `stage=tenant` 的审核单，列：小程序、版本、提交人、提交时间、`due_at` 倒计时、状态与领取人。可按状态（pending / claimed / expired）与关键字筛选，并提供「只看我领取的」。超过 `due_at` 的行 SHALL 倒计时标红并显示已过期标记。队列只显示租户级审核单，SHALL NOT 显示平台复核单或平台结论。

#### Scenario: 队列默认内容
- **WHEN** TenantReviewer 打开 `/reviews`
- **THEN** 表格列出本租户 `stage=tenant` 的待处理审核单，每行有 `due_at` 倒计时与「进入」操作

#### Scenario: 过期行
- **WHEN** 某审核单当前时间已超过 `due_at`
- **THEN** 该行倒计时显示为红色并带 `labels.review_state.expired` 标记

#### Scenario: 空队列
- **WHEN** 没有待处理审核单且未设置筛选
- **THEN** 显示空状态「暂无待审核版本」，不显示「清除筛选」

### Requirement: 领取与释放
`pending` 行 MUST 提供「领取」（`tenant.reviews.claim`，带 `expected_revision`），成功后状态变为 claimed 且领取人为当前用户。「释放」（`tenant.reviews.release`）只在领取人为当前用户或当前角色为 TenantOwner / TenantAdmin 时可用；TenantReviewer 面对他人领取的行 SHALL 看到禁用的释放按钮及原因。他人已领取的行 MUST 显示领取人与 2 小时自动释放倒计时，领取按钮禁用。

#### Scenario: 领取审核单
- **WHEN** TenantReviewer 对 `pending` 行点击「领取」
- **THEN** 该行状态变为 claimed，领取人显示为当前用户，出现「释放」

#### Scenario: 审核员不能释放他人领取
- **WHEN** TenantReviewer 查看被其他审核员领取的行
- **THEN** 「领取」禁用，「释放」禁用并提示「仅领取人或 TenantAdmin 可释放」，并显示自动释放倒计时

#### Scenario: 管理员释放他人领取
- **WHEN** TenantAdmin 对他人领取的行点击「释放」并确认
- **THEN** 调用 `tenant.reviews.release`，该行回到 pending

### Requirement: 审核工作台信息区
`reviews_detail` MUST 以 `tenant.reviews.get` 加载审核单，左栏展示版本信息、校验报告、包结构、声明能力 / scope 相对已批准集合的差异（新增项高亮）与该小程序的历史审核。所有信息只读；页面头部显示审核单 `stage`、`revision` 与 `due_at`。

#### Scenario: 查看能力差异
- **WHEN** 待审版本声明了已批准集合之外的 `phone` scope
- **THEN** 能力差异区把 `phone` 标为新增项

#### Scenario: 审核单不存在
- **WHEN** `tenant.reviews.get` 返回 `1002`
- **THEN** 显示 404 页与返回队列按钮

### Requirement: 工作台领取状态门控
工作台右栏（checklist 与裁决）MUST 只在审核单被当前用户领取时可编辑：未领取时整体禁用并提示「先领取」，同时提供「领取」；他人领取时显示领取人与自动释放倒计时，右栏禁用。裁决返回 `3204` 时 SHALL 提示「审核单已被释放，请重新领取」并刷新领取状态。

#### Scenario: 未领取进入工作台
- **WHEN** 审核员打开一个 pending 审核单
- **THEN** 右栏禁用并显示「先领取」，点击「领取」成功后右栏可编辑

#### Scenario: 领取已失效
- **WHEN** 审核员提交裁决，`tenant.reviews.decide` 返回 `3204`
- **THEN** 页面提示需重新领取，已勾选的 checklist 与原因保留

### Requirement: Checklist 与裁决表单
右栏 MUST 渲染本次审核所用模板的 checklist 各项，`required` 项未填写时 SHALL 阻止提交并标红。裁决为 `approve` / `reject` 单选；`reject` 时原因必填，长度规则来自生成的 `rules.tenant.reviews.decide`。提交调用 `tenant.reviews.decide{decision, reason?, checklist, expected_revision}`；服务端 `1001` 的 `details.fields`（如 `checklist.<key>`、`reason`）MUST 回填到对应项。

#### Scenario: 必填项未填
- **WHEN** 审核员选择「通过」但有一项 `required` checklist 未填写
- **THEN** 该项标红，提交按钮不发出请求

#### Scenario: 驳回缺少原因
- **WHEN** 审核员选择「驳回」且原因为空
- **THEN** 原因输入框显示必填错误，不发出请求

#### Scenario: 服务端字段错误
- **WHEN** `tenant.reviews.decide` 返回 `1001` 且 `details.fields` 含 `checklist.privacy_policy`
- **THEN** 对应 checklist 项标红并显示错误文案，其余输入保留

### Requirement: 裁决结果处理
裁决成功 MUST 提示结果、使队列数据失效并把工作台转为只读，显示最终裁决与原因。`3201` 时 SHALL 刷新并只读显示已有裁决；`3901` 时 MUST 保留勾选与原因并提供「查看最新」，刷新后以最新 `revision` 重新提交；开发者已撤回（审核单 `withdrawn` 或返回 `3103`）时 MUST 只读并说明已撤回；返回 `3202` 时显示 `error.review.reviewer_conflict` 并禁用裁决。

#### Scenario: 通过审核
- **WHEN** 审核员填写完整 checklist、选择「通过」并提交成功
- **THEN** 显示成功提示，工作台只读显示「已通过」，返回队列后该单不在待处理列表中

#### Scenario: 已被裁决
- **WHEN** 提交返回 `3201`
- **THEN** 页面刷新并只读显示该单现有的裁决结果，裁决按钮不可用

#### Scenario: 修订冲突
- **WHEN** 提交返回 `3901`
- **THEN** 显示「已被他人修改」与「查看最新」，勾选与原因保留，点击后 `expected_revision` 更新为最新值

#### Scenario: 开发者已撤回
- **WHEN** 打开的审核单状态为 `withdrawn`
- **THEN** 工作台只读，提示「开发者已撤回该版本」，不显示领取与裁决

### Requirement: MVP1 单级审核结果展示
MVP1 租户只运行 `tenant_only` 审核模式，租户通过即为最终结论。工作台与队列 SHALL NOT 显示「已转平台复核」「抽审」等平台复核相关提示或标签；通过后的结果 MUST 显示为版本已通过（`approved`）。

#### Scenario: 通过即终审
- **WHEN** 审核员在 MVP1 环境中通过一个审核单
- **THEN** 工作台显示版本已通过，页面上没有「已转平台复核」字样

### Requirement: 审核模板管理
`review-templates` 页 MUST 以 `tenant.review_templates.list/get` 展示模板及其 checklist 项，并以 `tenant.review_templates.create/update/delete` 维护；默认模板 SHALL 有明显标记。写按钮仅 TenantOwner、TenantAdmin 可见；TenantReviewer 不进入该路由，只在工作台读取模板。删除为危险动作，需二次确认，对无权角色禁用不隐藏。

#### Scenario: 新建模板
- **WHEN** TenantAdmin 新建包含 3 个 checklist 项的模板并保存
- **THEN** 模板列表新增该模板，展开可见 3 个项及其必填标记

#### Scenario: 删除模板确认
- **WHEN** TenantAdmin 点击删除模板
- **THEN** 弹出确认对话框，确认后才调用 `tenant.review_templates.delete`

### Requirement: 本租户小程序管控
`apps` 页 MUST 以 `tenant.apps.list` 列出本租户小程序及 `state`、`listing`。强制下架（`tenant.apps.force_offline`）与封禁（`tenant.apps.suspend`）为危险动作，原因必填（未填时不提交；服务端 `1001` 回填，AC-LST-03），无权角色禁用不隐藏。「恢复」（`tenant.apps.restore`）只对 `listing=tenant_offline` 可用，`platform_offline` 时 SHALL 禁用并说明由平台下架；`suspended` 小程序提供「解封」。

#### Scenario: 强制下架
- **WHEN** TenantAdmin 对 listed 小程序填写原因并确认强制下架
- **THEN** 该行 `listing` 显示为 `labels.listing.tenant_offline`，出现「恢复」

#### Scenario: 平台下架不可恢复
- **WHEN** 小程序 `listing=platform_offline`
- **THEN** 「恢复」按钮禁用，提示「由平台下架，租户无法恢复」

### Requirement: 租户成员管理
`members` 页 MUST 以 `tenant.members.list` 列出成员与角色，以 `tenant.members.add/change_role/remove` 维护。授予、修改或移除 `tenant_admin` 仅 TenantOwner 可执行：TenantAdmin 的角色选项中 `tenant_admin` 禁用，对 tenant_admin 行的改角色与移除按钮禁用（AC-SET-05）；TenantOwner 行不可移除。改角色 MUST 先完成 MFA step-up。移除为危险动作，需确认。

#### Scenario: Admin 不能任命 Admin
- **WHEN** TenantAdmin 打开添加成员或改角色表单
- **THEN** 角色选项 `tenant_admin` 禁用并提示「仅 TenantOwner 可授予」

#### Scenario: Owner 行
- **WHEN** 任何角色查看 TenantOwner 所在行
- **THEN** 该行「移除」按钮禁用

### Requirement: 基础设置与审核模式只读
`settings` 页 MUST 提供 general 与 review-mode 页签，读 `tenant.settings.get`。review-mode 页签在 MVP1 SHALL 只读显示当前审核模式「仅租户审核（`tenant_only`）」，不提供修改控件，不展示含平台审核的选项。general 页签保存调用 `tenant.settings.update` 并带 `expected_revision`，`3901` 时保留输入并提供「查看最新」。

#### Scenario: Owner 查看审核模式
- **WHEN** TenantOwner 打开 `/settings?tab=review-mode`
- **THEN** 页面只读显示「仅租户审核」，没有单选项或保存按钮

#### Scenario: 设置保存冲突
- **WHEN** general 页签保存时 `tenant.settings.update` 返回 `3901`
- **THEN** 表单保留输入，显示「查看最新」，刷新后可重新提交

### Requirement: 页面状态
租户后台所有 MVP1 页面 MUST 使用共享状态组件呈现 loading、empty、no-results、可重试错误（`1003`/`1005`，保留旧数据并显示 `request_id`）、403（`1103`）、404、`3901` 冲突、`1304` 配额与离线；`1005` 期间写按钮按 `Retry-After` 倒计时禁用，离线时所有写按钮禁用；`1301` 按底座规则弹窗后退出登录。

#### Scenario: 限流
- **WHEN** 领取审核单返回 `1005` 且 `Retry-After=30`
- **THEN** 显示限流提示与 30 秒倒计时，期间「领取」按钮禁用

#### Scenario: 列表加载失败可重试
- **WHEN** 审核队列刷新时返回 `1003`
- **THEN** 表格保留上次数据并标为过期，显示错误、`request_id` 与「重试」

### Requirement: 页面正文多语言
租户后台 MVP1 页面的正文、表单标签、状态枚举、checklist 外的提示文案 MUST 使用 `page.*`、`labels.*`、`error.*` 词条，zh-CN / en-US / ja-JP 三种语言 key 集合相等；租户覆盖词条只作用于 `page.*` / `labels.*`。checklist 项标签 SHALL 按当前语言取 `label_i18n` 对应值。

#### Scenario: 日语工作台
- **WHEN** 审核员把语言切换为 ja-JP 后打开审核工作台
- **THEN** 区块标题、按钮、状态标签显示日语；checklist 项显示其 `label_i18n` 的 ja-JP 文本
