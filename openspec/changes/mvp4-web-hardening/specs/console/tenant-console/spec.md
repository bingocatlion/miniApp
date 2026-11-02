# Spec Delta

## Purpose

定义 Owl 租户管理后台（`apps/tenant`）各页面对租户人员可观察的行为：每个角色看到的页面与按钮、调用的方法、错误码处理、页面状态、品牌与自定义域名，以及写操作的加固、可访问性与体积要求。

## ADDED Requirements

### Requirement: 租户后台危险动作禁用不隐藏
租户管理后台中属于 consoles §5.2 危险动作类别（删除、吊销、封禁、强制下架、轮换密钥）的按钮，当前角色无对应方法权限时 MUST 保持可见但禁用，并以 `title` 与可被读屏读出的说明显示由 `permissions.json` 计算的原因；其余写按钮无权限时 SHALL 隐藏。判定只看 `auth.user_info.buttons[]`，与页面路由角色无关。

#### Scenario: 缺少强制下架权限
- **WHEN** 能进入 `apps` 页的用户其 `buttons[]` 不含 `tenant.apps.force_offline`
- **THEN** 每行的“强制下架”按钮可见但禁用，原因列出 `permissions.json` 中该方法的角色与当前角色，点击不发出请求

#### Scenario: 非危险动作隐藏
- **WHEN** TenantHostAdmin 打开 `host-apps`
- **THEN** “登记宿主”按钮不渲染

### Requirement: 租户后台 MFA step-up
调用 authn-authz §7 列出的租户方法（`tenant.host_apps.keys.create/rotate/revoke`、`tenant.settings.update`、`tenant.domains.*`、`tenant.members.change_role`）返回 `1104 MfaRequired` 时，页面 MUST 弹出 TOTP 输入框，以 `details.challenge_id` 调用 `auth.mfa.verify{challenge_id, totp}`，成功后以同一 `request_id` 重放原请求；取消时 SHALL 不重放并保留原表单输入。

#### Scenario: 签发 Host Key 需 TOTP
- **WHEN** TenantHostAdmin 在 5 分钟内未做过 TOTP 校验，点击签发 Host Key
- **THEN** 服务端返回 `1104`，页面弹出 TOTP 框；校验成功后原请求以同一 `request_id` 重放，弹出一次性密钥展示框

#### Scenario: 5 分钟内免验
- **WHEN** 同一会话在 TOTP 校验成功后 5 分钟内再次轮换 Host Key
- **THEN** 服务端直接成功，页面不弹 TOTP 框

### Requirement: 租户后台限流倒计时
任一写操作最终返回 `1005 RateLimited` 时，页面 MUST 显示限流提示与按 `Retry-After`（缺省时取 `RateLimit-Reset`）计算的倒计时；倒计时结束前触发该请求的按钮 SHALL 禁用，表单输入 SHALL 保留。列表读取遇到 `1005` 时显示可重试错误并保留上次数据。

#### Scenario: 域名验证被限流
- **WHEN** `tenant.domains.verify` 返回 `1005` 且 `Retry-After: 60`
- **THEN** 显示 60 秒倒计时，“验证”按钮禁用；60 秒后恢复可用

### Requirement: 租户后台离线横幅
`navigator.onLine` 为 false 时，租户管理后台 MUST 在顶部显示离线横幅并禁用全部写按钮（包括弹窗内的提交按钮与审核工作台的裁决按钮）；已加载的数据保持显示。恢复联网后横幅消失，按钮恢复到门控决定的状态。

#### Scenario: 审核中断网
- **WHEN** TenantReviewer 已领取审核并在工作台填写 checklist 时网络断开
- **THEN** 出现离线横幅，“提交裁决”按钮禁用，已勾选的 checklist 与原因保留；恢复联网后按钮可用

### Requirement: 自定义域名下的品牌与登录
通过已激活的租户自定义域名访问时，租户管理后台 MUST 在渲染登录页之前以当前域名调用 `public.tenant_branding.get`，应用该租户的名称、Logo、主色、图标与可选语言；登录 SHALL 以该域名解析出的租户查找账号，其他租户的账号得到 `1100` 登录失败提示。域名未绑定租户（`1300`）时 SHALL 显示“域名未绑定租户”页面且不显示登录表单。

#### Scenario: 自定义域名打开登录页
- **WHEN** 访问已激活的 `console.acme.example` 登录页
- **THEN** 标题、Logo、主色与语言选项为该租户品牌，页面在品牌加载完成后才渲染登录表单

#### Scenario: 他租户账号
- **WHEN** 在租户 A 的自定义域名用租户 B 的账号口令登录
- **THEN** 显示 `1100` 用户名或口令错误提示，不泄露账号是否存在于其他租户

#### Scenario: 域名未绑定
- **WHEN** 访问一个未验证或未激活的域名
- **THEN** 显示“域名未绑定租户”页面，没有登录表单与 `auth.login` 请求

### Requirement: 自定义域名间的会话隔离
租户管理后台 MUST 只把会话凭据保存在当前源（origin）的本地存储中，SHALL NOT 写入任何承载凭据的 Cookie；在一个自定义域名登录后，同一浏览器访问另一个租户域名或共享域名时 SHALL 处于未登录状态。

#### Scenario: 两个租户域名并存
- **WHEN** 用户在 `console.acme.example` 登录后，在同一浏览器打开租户 B 的 `console.beta.example`
- **THEN** 租户 B 域名显示其品牌的登录页，不携带租户 A 的凭据，且两个域名的 `document.cookie` 中均无凭据

### Requirement: 租户后台可访问性与响应式
租户管理后台 consoles §6.2 的每个路由 MUST 通过 `@axe-core/playwright` 检查且零 serious / critical；全部交互可用键盘完成，弹窗与抽屉焦点受限并在关闭后归还；租户主色与文字对比度不足 4.5:1 时自动改用深色或浅色文字；宽度小于 768 px 时侧栏变为抽屉、详情页签变为下拉选择。

#### Scenario: 低对比度品牌
- **WHEN** 租户主色为浅黄色且与白字对比度低于 4.5:1
- **THEN** 主按钮文字自动改为深色，axe 检查无对比度 serious 问题

### Requirement: 租户后台体积与首屏预算
租户管理后台登录页 MUST NOT 请求 `.wasm`；生产构建中 `mp_console_tenant` wasm gzip 体积 SHALL 不超过 380 KB，TS 回退入口 gzip 不超过 60 KB；品牌请求失败 3 次后使用默认品牌并显示警告条，不阻塞登录。

#### Scenario: 品牌接口失败
- **WHEN** `public.tenant_branding.get` 连续 3 次超时
- **THEN** 登录页以默认 Owl 品牌渲染并显示警告条，用户仍可登录
