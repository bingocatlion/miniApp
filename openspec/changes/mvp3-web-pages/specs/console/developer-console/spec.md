# Spec Delta

## Purpose

定义 Owl 开发者后台（`web/apps/developer`）的可观察页面行为：组织、小程序、版本、审核、发布、服务器对接与开放能力管理，包括各角色可见的页面、按钮门控、调用的方法和错误状态。

## ADDED Requirements

### Requirement: 开放能力页签的读门控
`apps_detail` 的 credentials、webhooks、authorizations、files 四个页签 MUST 只在当前用户 `buttons[]` 含对应读方法（`dev.oauth_client.get`、`dev.webhooks.deliveries.list`、`dev.authorizations.list`、`dev.files.list`）时显示，否则 SHALL 隐藏；直接以 `?tab=` 访问被隐藏的页签 MUST 渲染 403 页面，不发出该读方法请求。

#### Scenario: Editor 看不到凭证页签
- **WHEN** DeveloperEditor 打开某小程序详情
- **THEN** 页签栏不显示凭证与服务器、Webhook、授权用户、文件

#### Scenario: Editor 直达被隐藏页签
- **WHEN** DeveloperEditor 访问 `/apps/detail/<app>?tab=credentials`
- **THEN** 页面渲染 403，且没有 `dev.oauth_client.get` 请求

### Requirement: OAuth 客户端环境切换
凭证页签 MUST 提供 sandbox / production 环境切换，当前环境写入 `?env=` 并在刷新后保持；`dev.oauth_client.get`、`dev.oauth_client.update`、`dev.oauth_client.secret.rotate` MUST 携带当前环境。两套环境的配置与 secret 相互独立展示。

#### Scenario: 切换到 sandbox
- **WHEN** DeveloperAdmin 在凭证页签选择 sandbox
- **THEN** URL 带 `?env=sandbox`，页面以 `env=sandbox` 重新请求 `dev.oauth_client.get` 并显示 sandbox 的 `client_id`

### Requirement: OAuth 客户端配置表单
表单 MUST 显示只读 `client_id`，可编辑 `token_endpoint_auth_method`、`jwks`、`redirect_uris[]`、`allowed_domains{request,upload,download,socket}`、`ip_allowlist[]`，提交 `dev.oauth_client.update` 时 MUST 携带 `expected_revision`。前端校验：redirect 为 https 或自定义 scheme；域名拒绝裸 `*`、允许 `*.example.com`；IP 为 CIDR；`jwks` 为 JSON 且每个 key 含 `kty` 与 `kid`。

#### Scenario: 拒绝裸通配
- **WHEN** 用户在 request 域名中输入 `*` 并提交
- **THEN** 该字段显示校验错误，不发出 `dev.oauth_client.update`

#### Scenario: 并发修改
- **WHEN** 提交返回 `3901 RevisionConflict`
- **THEN** 表单保留用户输入，显示「已被他人修改」与「查看最新」，点击后刷新数据并更新 `expected_revision`

#### Scenario: 服务端字段错误
- **WHEN** 提交返回 `1001`，`details.fields=["redirect_uris[1]"]`
- **THEN** 第二个 redirect 输入框显示错误

### Requirement: 认证方式按 auth_tier 限制
当租户 `auth_tier` 不是企业版时，`private_key_jwt` 选项 MUST 禁用并显示需要企业版的说明；服务端仍返回 `1304` 且 `details.quota.name=auth_tier` 时，页面 SHALL 显示配额提示，不改变已保存的认证方式。

#### Scenario: 标准版租户
- **WHEN** 标准版租户下的 DeveloperAdmin 打开认证方式下拉
- **THEN** `private_key_jwt` 选项禁用并显示需要企业版

#### Scenario: 绕过前端
- **WHEN** `dev.oauth_client.update` 返回 `1304`，`details.quota.name=auth_tier`
- **THEN** 页面显示配额提示，表单中的认证方式恢复为已保存值

### Requirement: 密钥轮换与一次性展示
AppSecret（`dev.apps.secret.rotate`）与 client_secret（`dev.oauth_client.secret.rotate`）MUST 只显示掩码和轮换时间。轮换按钮属于危险动作，无权限时 MUST 禁用并显示所需角色。轮换前 SHALL 二次确认并提示旧 secret 立即失效；服务端返回 `1104` 时 MUST 完成 TOTP step-up 后以同一 `request_id` 重发。成功后新 secret MUST 在一次性展示框中显示。

#### Scenario: 轮换 client_secret
- **WHEN** DeveloperAdmin 确认轮换 production client_secret，step-up 通过后服务端返回 `client_secret`
- **THEN** 一次性展示框显示新 secret；点遮罩或按 Esc 不能关闭；复制并勾选「我已保存」后才能关闭，关闭后页面只显示掩码

#### Scenario: 环境隔离
- **WHEN** 轮换 sandbox client_secret 成功
- **THEN** production 区块的掩码与轮换时间不变

#### Scenario: 需要 step-up
- **WHEN** `dev.apps.secret.rotate` 返回 `1104` 且带 `challenge_id`
- **THEN** 弹出 TOTP 输入，验证通过后自动重发轮换请求，请求头 `request_id` 与首次一致

### Requirement: scope 展示与申请
页面 MUST 以标签展示小程序已批准的 scope 与能力。申请入口 MUST 以 `dev.apps.capabilities.request` 门控，无权限时隐藏；申请对话框 MUST 要求选择 `capabilities[]` 或 `scopes[]` 中至少一项并填写 `purpose`，提交成功后 SHALL 提示「随下一次审核由租户确认」。

#### Scenario: Viewer 无申请入口
- **WHEN** DeveloperViewer 浏览小程序详情
- **THEN** 页面上没有 scope 申请按钮

#### Scenario: 提交申请
- **WHEN** 有权限的用户选择 `phone` 并填写用途后提交
- **THEN** 调用 `dev.apps.capabilities.request{capabilities, scopes:["phone"], purpose}`，成功后显示待租户确认提示

### Requirement: Webhook 配置与测试
Webhook 配置 MUST 包含 `webhook_url`（仅 https）与事件多选，随 `dev.oauth_client.update` 保存。「测试」按钮 MUST 调用 `dev.oauth_client.webhook.test`，结果 SHALL 显示 HTTP 状态、耗时和 `X-MP-Signature` 头示例；测试失败 MUST 显示接收端返回的状态，不影响已保存配置。Webhook 写按钮无权限时隐藏。

#### Scenario: 非 https
- **WHEN** 用户输入 `http://hook.example.com` 并保存
- **THEN** 字段显示校验错误，不发出保存请求

#### Scenario: 测试成功
- **WHEN** 点击测试，接收端返回 200
- **THEN** 结果区显示 200、耗时毫秒数和签名头示例 `t=…,v1=…`

### Requirement: Webhook 投递记录与重投
投递记录 MUST 调用 `dev.webhooks.deliveries.list` 分页展示 event_id、事件、状态（pending / delivered / failed / disabled，文案经 `labels.*`）、尝试次数、最近响应和下一次重试时间，支持按状态筛选。`failed` 行 SHALL 提供「重投」（`dev.webhooks.deliveries.redeliver`），成功后该行刷新且 event_id 不变。

#### Scenario: 重投失败投递
- **WHEN** DeveloperAdmin 对 `failed` 行点击重投并成功
- **THEN** 该行状态刷新，event_id 与重投前相同

#### Scenario: 已投递成功的行
- **WHEN** 列表中某行状态为 delivered
- **THEN** 该行不显示重投按钮

#### Scenario: 筛选无结果
- **WHEN** 按 failed 筛选且结果为 0
- **THEN** 显示当前筛选条件和「清除筛选」，而不是空状态引导

### Requirement: 授权用户统计与查询
授权用户页签 MUST 调用 `dev.authorizations.stats` 显示授权总数、近期新增与撤销、scope 分布，并提供按 openid 查询（`dev.authorizations.list?openid=`），结果显示已授 scope、授权时间。该页签只读，MUST NOT 提供代用户撤销的操作。

#### Scenario: 按 openid 查询
- **WHEN** DeveloperAdmin 输入一个 openid 并查询
- **THEN** 只显示本小程序下该 openid 的授权记录

#### Scenario: openid 不存在
- **WHEN** 查询结果为空
- **THEN** 显示无结果状态与清除条件按钮

### Requirement: 文件管理
文件页签 MUST 调用 `dev.files.list` 分页展示文件元数据（文件 id、文件名、类型、大小、所属 openid、上传时间），不展示文件内容。删除（`dev.files.delete`）属于危险动作，无权限时 MUST 禁用并显示所需角色；删除前 SHALL 确认，成功后该行移除。

#### Scenario: 删除文件
- **WHEN** DeveloperAdmin 确认删除一个文件并成功
- **THEN** 该行从列表移除，总数减一

#### Scenario: 文件已不存在
- **WHEN** 删除返回 `1002`
- **THEN** 显示资源不存在提示并刷新列表

### Requirement: 开放能力页签的通用状态
上述四个页签 MUST 使用共享状态组件覆盖：首次加载骨架；`1003`、`1005` 可重试错误（保留上次数据并显示 `request_id`，`1005` 倒计时内禁用按钮）；`1103` 渲染 403；离线横幅且全部写按钮禁用。

#### Scenario: 限流
- **WHEN** `dev.webhooks.deliveries.list` 返回 `1005` 且 `Retry-After: 30`
- **THEN** 显示 30 秒倒计时，倒计时结束前重投与测试按钮禁用

### Requirement: 文档中心入口
侧栏「文档中心」MUST 打开内嵌页面，地址取构建变量 `VITE_MP_DOCS_URL`（指向官网 `/docs/`），并提供在新窗口打开的链接；该菜单对开发者后台全部角色可见。

#### Scenario: 打开文档中心
- **WHEN** 任一角色点击侧栏「文档中心」
- **THEN** 内容区加载 `VITE_MP_DOCS_URL` 指向的文档站首页，并显示「在新窗口打开」链接
