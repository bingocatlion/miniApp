# Spec Delta

## Purpose

定义 Owl 平台管理后台（`apps/operations`）各页面对平台运营人员可观察的行为：每个角色看到的页面与按钮、调用的方法、错误码处理、页面状态、租户上下文、第二审批与紧急开关，以及写操作的加固、可访问性与体积要求。

## ADDED Requirements

### Requirement: 运营后台危险动作禁用不隐藏
平台管理后台中属于 consoles §5.2 危险动作类别（删除、吊销、封禁、强制下架、回滚、轮换密钥）的按钮，当前用户 `buttons[]` 不含对应方法时 MUST 保持可见但禁用，并以 `title` 与可被读屏读出的说明显示由 `permissions.json` 计算的原因；其余写按钮无权限时 SHALL 隐藏。

#### Scenario: Reviewer 看到禁用的强制下架
- **WHEN** PlatformReviewer 打开 `apps`
- **THEN** “强制下架”“封禁”按钮可见但禁用，原因显示“需要 PlatformAdmin / PlatformSecurity（当前 PlatformReviewer）”，点击不发出请求

### Requirement: 运营后台全部写操作 step-up
平台管理后台的每个 `admin.*` 写方法与 `admin.approvals.approve` 返回 `1104 MfaRequired` 时，页面 MUST 弹出 TOTP 输入框，以 `details.challenge_id` 调用 `auth.mfa.verify{challenge_id, totp}`，成功后以同一 `request_id` 重放原请求；取消时 SHALL 不重放并保留原表单输入。

#### Scenario: 领取复核也需 step-up
- **WHEN** PlatformReviewer 在 5 分钟内未做过 TOTP 校验，点击领取复核
- **THEN** 服务端返回 `1104`，弹出 TOTP 框；校验成功后以同一 `request_id` 重放 `admin.reviews.claim` 成功，该行显示为本人已领取

### Requirement: 第二审批结果表现
任一写操作返回 HTTP 202 与 `3902 SecondApprovalRequired` 时，页面 MUST 显示“已登记，待第二审批”结果与 `details.approval_id`，并说明动作尚未执行、资源状态不变；顶栏待审批徽标加一，并按 `approval_id` 轮询 `admin.approvals.list` 直到该审批变为 `executed`、`rejected` 或 `expired`，届时徽标减一并提示结果。

#### Scenario: 封禁租户待审批
- **WHEN** PlatformAdmin 封禁租户并通过 step-up，服务端返回 `3902` 与 `approval_id`
- **THEN** 显示待第二审批结果与该 `approval_id`，租户列表中该租户仍为 active，顶栏徽标加一

#### Scenario: 审批被执行
- **WHEN** 另一位审批人批准该审批且其状态变为 `executed`
- **THEN** 发起人顶栏徽标减一，弹出“已执行”提示，租户列表刷新后该租户为 suspended

### Requirement: 审批队列的审批资格门控
`approvals` 页每一行 MUST 显示动作、发起人、到期时间与允许审批的角色（取 `permissions.json` 中该动作方法的 `secondApprover`）。本人发起的行，或当前角色不在该行允许审批角色内时，批准与拒绝按钮 SHALL 禁用并显示原因；批准成功后该行变为 `executed`，执行失败时审批保持 `pending` 并按返回的错误码提示。

#### Scenario: 本人发起不可批准
- **WHEN** 发起封禁租户的 PlatformAdmin 打开 `approvals`
- **THEN** 该行“批准”“拒绝”按钮禁用，原因显示“不能审批本人发起的动作”

#### Scenario: 执行失败保持待审批
- **WHEN** 审批人批准时原动作执行返回 `3103`
- **THEN** 页面显示 `3103` 对应提示，该行仍为 `pending`

### Requirement: 紧急开关面板
`system` 页 MUST 显示 `platform_settings` 中 `kill.dist.search`、`kill.webhook.delivery`、`kill.package.upload`、`kill.cdn` 四个紧急开关的当前状态与修订号，开关的含义说明随当前语言显示。切换开关 SHALL 先弹出说明影响范围的确认框，经 step-up 后，以 `admin.system.settings` 携带 `expected_revision` 提交；成功后提示“≤ 30 秒全平台生效”；`3901` 时进入冲突态并提供“查看最新”。

#### Scenario: 打开上传紧急开关
- **WHEN** PlatformOps 打开 `kill.package.upload` 并确认、通过 step-up
- **THEN** 发出携带 `expected_revision` 的 `admin.system.settings`，成功后开关显示为开启并提示 30 秒内生效

#### Scenario: 并发修改
- **WHEN** 提交时服务端返回 `3901` 与 `details.current_revision`
- **THEN** 开关保持提交前的显示，页面显示冲突提示与“查看最新”，点击后重新读取并更新修订号

### Requirement: 运营后台限流可视化
平台管理后台 MUST 在任一写操作最终返回 `1005` 时显示按 `Retry-After`（缺省时取 `RateLimit-Reset`）计算的倒计时并禁用触发按钮至到期；当响应头 `RateLimit-Remaining` 低于额度的 10% 时 SHALL 在顶栏显示一次限流预警，并把列表自动刷新间隔加倍，回到 10% 以上后恢复。

#### Scenario: 剩余额度不足
- **WHEN** 列表响应的 `RateLimit-Remaining` 低于 `RateLimit-Limit` 的 10%
- **THEN** 顶栏显示限流预警，`approvals` 的自动轮询间隔由 15 秒变为 30 秒

### Requirement: 运营后台离线横幅
`navigator.onLine` 为 false 时，平台管理后台 MUST 在顶部显示离线横幅并禁用全部写按钮；已加载的数据保持显示。恢复联网后横幅消失，按钮恢复到门控决定的状态。

#### Scenario: 审批页断网
- **WHEN** PlatformSecurity 在 `approvals` 页网络断开
- **THEN** 出现离线横幅，批准与拒绝按钮禁用；恢复联网后横幅消失，按钮恢复可用

### Requirement: 运营后台可访问性与体积预算
平台管理后台 consoles §6.3 的每个路由 MUST 通过 `@axe-core/playwright` 检查且零 serious / critical，全部交互可用键盘完成；登录页 SHALL NOT 请求 `.wasm`，生产构建中不含 `im` 的 `mp_console_ops` wasm gzip 体积不超过 400 KB，TS 回退入口 gzip 不超过 60 KB。

#### Scenario: 键盘完成审批
- **WHEN** PlatformSecurity 只用键盘在 `approvals` 打开一条审批、通过 step-up 并批准
- **THEN** 批准成功，弹窗关闭后焦点回到该行
