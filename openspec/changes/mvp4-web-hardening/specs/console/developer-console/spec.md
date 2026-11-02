# Spec Delta

## Purpose

定义 Owl 开发者后台（`apps/developer`）各页面对开发者可观察的行为：每个角色看到的页面与按钮、调用的方法、错误码处理、页面状态，以及写操作的加固、可访问性与体积要求。

## ADDED Requirements

### Requirement: 开发者后台危险动作禁用不隐藏
开发者后台中属于 consoles §5.2 危险动作类别（删除、吊销、回滚、轮换密钥）的按钮，当前角色无对应方法权限时 MUST 保持可见但禁用，并以 `title` 与可被读屏读出的说明显示原因“需要 <角色>（当前 <角色>）”，原因由 `permissions.json` 计算；其余写按钮无权限时 SHALL 隐藏。

#### Scenario: Viewer 看到禁用的删除
- **WHEN** DeveloperViewer 打开 `apps_detail`
- **THEN** “删除小程序”按钮可见但禁用，悬停与读屏均给出“需要 DeveloperOwner（当前 DeveloperViewer）”，点击不发出请求

#### Scenario: 非危险动作隐藏
- **WHEN** DeveloperViewer 打开 `apps`
- **THEN** “登记小程序”按钮不渲染

### Requirement: 开发者后台 MFA step-up
调用 authn-authz §7 列出的开发者方法（`dev.apps.secret.rotate`、`dev.oauth_client.secret.rotate`、`dev.orgs.transfer_ownership`）返回 `1104 MfaRequired` 时，页面 MUST 弹出 TOTP 输入框，以 `details.challenge_id` 调用 `auth.mfa.verify{challenge_id, totp}`，成功后以同一 `request_id` 重放原请求；用户取消时 SHALL 不重放，原表单与输入保留。

#### Scenario: 轮换 AppSecret 需 TOTP
- **WHEN** DeveloperAdmin 在 5 分钟内未做过 TOTP 校验，点击轮换 AppSecret 并确认
- **THEN** 服务端返回 `1104`，页面弹出 TOTP 框；输入正确动态码后原请求以同一 `request_id` 重放成功，并弹出一次性密钥展示框

#### Scenario: 取消 step-up
- **WHEN** TOTP 框弹出后用户点击取消
- **THEN** 不发出重放请求，页面无状态变化，原确认弹窗保持打开

### Requirement: 开发者后台限流倒计时
任一写操作最终返回 `1005 RateLimited` 时，页面 MUST 显示限流提示与按 `Retry-After`（缺省时取 `RateLimit-Reset`）计算的倒计时；倒计时结束前触发该请求的按钮 SHALL 禁用，表单输入 SHALL 保留。列表读取遇到 `1005` 时显示可重试错误并保留上次数据。

#### Scenario: 提审被限流
- **WHEN** 提交审核返回 `1005` 且 `Retry-After: 30`
- **THEN** 显示 30 秒倒计时，“提交审核”按钮禁用；30 秒后按钮恢复可用

### Requirement: 开发者后台离线横幅
`navigator.onLine` 为 false 时，开发者后台 MUST 在顶部显示离线横幅并禁用全部写按钮（包括弹窗内的提交按钮）；已加载的列表与详情保持显示。恢复联网后横幅消失，按钮恢复到门控决定的状态。

#### Scenario: 上传页断网
- **WHEN** 用户在 `versions_upload` 页网络断开
- **THEN** 出现离线横幅，“开始上传”按钮禁用；恢复联网后横幅消失

### Requirement: 开发者后台可访问性与响应式
开发者后台 consoles §6.1 的每个路由 MUST 通过 `@axe-core/playwright` 检查且零 serious / critical；全部交互可用键盘完成，弹窗与抽屉打开时焦点被限制在其中、关闭后焦点回到触发元素；宽度小于 768 px 时侧栏变为抽屉、详情页签变为下拉选择。

#### Scenario: 键盘完成发布
- **WHEN** DeveloperAdmin 只用键盘在 `apps_detail?tab=releases` 打开发布面板、填写比例并提交
- **THEN** 发布成功，弹窗关闭后焦点回到“发布”按钮

#### Scenario: 平板宽度
- **WHEN** 以 767 px 视口打开 `apps_detail`
- **THEN** 侧栏收为抽屉，页签显示为下拉选择

### Requirement: 开发者后台体积与首屏预算
开发者后台登录页 MUST NOT 请求 `.wasm`；生产构建中 `mp_console_dev` wasm gzip 体积 SHALL 不超过 380 KB，TS 回退入口 gzip 不超过 60 KB；业务页面按路由懒加载，超出预算时 CI 失败。

#### Scenario: 登录页不加载 wasm
- **WHEN** 未登录用户打开开发者后台登录页
- **THEN** 网络记录中没有 `.wasm` 请求
