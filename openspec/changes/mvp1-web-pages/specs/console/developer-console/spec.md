# Spec Delta

## Purpose

定义 Owl 开发者后台（`apps/developer`，aud `mp-dev`）业务页面的可观察行为：账号与组织、小程序登记、版本上传与提审、审核记录、发布与上下架、宿主绑定申请，以及各开发者角色看到什么、哪些按钮隐藏或禁用、错误码如何呈现。

## ADDED Requirements

### Requirement: 注册与邮箱验证
登录页 `register` 子模块 MUST 以 `auth.register` 提交注册，成功后切换到 `verify-email` 子模块提示查收验证邮件；携带 `token` 打开 `verify-email` 时 SHALL 调用 `auth.verify_email{token}`。邮箱未验证的账号登录后 MUST 只能停留在验证提示页（AC-ORG-01）。服务端 `1201` 与 `1001` SHALL 回填到对应表单项。

#### Scenario: 注册后进入验证提示
- **WHEN** 访客在 `/login/register` 填写邮箱、显示名、口令并提交，`auth.register` 返回成功
- **THEN** 页面切换到 `/login/verify-email`，提示查收验证邮件，且不进入工作台

#### Scenario: 未验证邮箱登录
- **WHEN** 邮箱未验证的开发者账号登录成功
- **THEN** 页面停留在验证提示页，访问 `/apps` 等业务路由不渲染业务内容

#### Scenario: 邮箱已注册
- **WHEN** `auth.register` 返回 `1201`
- **THEN** 邮箱输入框下显示 `error.user.exists` 文案，其余已填内容保留

### Requirement: 找回口令与登录二次验证
登录页 `reset-pwd` 子模块 MUST 以 `auth.password.reset` 提交找回口令请求；`pwd-login` 收到 `1104` 时 SHALL 切换到 `totp` 子模块并以 `auth.login{totp}` 完成登录。字段校验规则 MUST 来自生成的 `rules.<methodId>`，页面不得自写长度或强度规则。

#### Scenario: 需要 TOTP
- **WHEN** 已启用 TOTP 的开发者提交用户名口令，`auth.login` 返回 `1104` 与 `details.challenge_id`
- **THEN** 页面切换到 `/login/totp`，提交 6 位动态码后进入工作台

#### Scenario: 找回口令字段错误
- **WHEN** `auth.password.reset` 返回 `1001` 且 `details.fields` 含 `email`
- **THEN** 邮箱输入框显示字段错误，表单不清空

### Requirement: 接受组织邀请
`invites-accept` 页 MUST 读取 URL 中的邀请 `token` 并调用 `dev.invites.accept{token}`；未登录时 SHALL 跳转 `login?redirect=<当前 URL>`，登录后回到本页继续。成功后 MUST 刷新 `auth.user_info.orgs[]` 并把新组织设为当前组织。

#### Scenario: 未登录打开邀请链接
- **WHEN** 未登录用户打开 `/invites/accept?token=t1`
- **THEN** 页面跳转到 `/login?redirect=%2Finvites%2Faccept%3Ftoken%3Dt1`，登录后回到邀请页

#### Scenario: 邀请过期
- **WHEN** `dev.invites.accept` 返回 `1002`
- **THEN** 页面显示邀请已失效的结果页（`error.resource.not_found` 文案）与返回工作台按钮

#### Scenario: 席位已满
- **WHEN** `dev.invites.accept` 返回 `1304`
- **THEN** 页面显示配额状态，列出 `details.quota` 的名称、上限与已用

### Requirement: 工作台与无组织引导
工作台 `home` MUST 以 `dev.orgs.list` 与 `dev.apps.list` 展示我的组织与当前组织最近版本、待办（校验失败、被驳回、灰度中）。`auth.user_info.orgs[]` 为空时 SHALL 显示空状态，主动作打开 `orgs` 页的创建组织表单。

#### Scenario: 没有组织
- **WHEN** 新注册的开发者首次进入工作台且 `orgs[]` 为空
- **THEN** 页面显示「创建组织」空状态，点击后进入 `/orgs` 并打开创建表单

#### Scenario: 待办项
- **WHEN** 当前组织有版本处于 `invalid` 或 `rejected`
- **THEN** 待办区列出这些版本，点击进入对应 `versions_detail`

### Requirement: 组织创建与资料维护
`orgs` 页 MUST 以 `dev.orgs.create` 创建组织，创建后组织为 `pending` 并提示等待租户审批（AC-ORG-02）。`orgs_detail` 资料页签 SHALL 以 `dev.orgs.update` 带 `expected_revision` 保存；`3901` 时 MUST 保留输入并提供「查看最新」。`pending` 组织下登记小程序返回 `1103` 时 SHALL 提示等待入驻审批（AC-ORG-03）。

#### Scenario: 新建组织待审批
- **WHEN** 开发者提交组织名称、简介与租户并创建成功
- **THEN** 组织列表出现该组织，状态标签为 `labels.org_state.pending`，并提示「等待租户审批」

#### Scenario: 并发修改资料
- **WHEN** 两名管理员同时编辑资料，后提交者收到 `3901`
- **THEN** 表单保留后提交者的输入，显示「已被他人修改」与「查看最新」，点击后刷新数据与 `expected_revision`

### Requirement: 组织成员与邀请
`orgs_detail` 的成员与邀请页签 MUST 只对持有 `dev.members.list` 的角色显示（DevAdmin+），其余角色直接访问该页签 SHALL 显示 403。邀请角色选项中 `admin` MUST 仅 DeveloperOwner 可选（AC-ORG-05）；移除成员、删除组织为危险动作，MUST 禁用不隐藏并显示所需角色；转让所有权仅 DeveloperOwner 可见。

#### Scenario: Admin 邀请成员
- **WHEN** DeveloperAdmin 打开邀请表单
- **THEN** 角色选项中 `admin` 禁用，`editor`、`viewer` 可选，提交调用 `dev.members.invite`

#### Scenario: Editor 看不到成员页签
- **WHEN** DeveloperEditor 打开 `/orgs/detail/o1`
- **THEN** 只显示资料页签，访问 `?tab=members` 显示 403 状态

#### Scenario: 删除组织按钮禁用
- **WHEN** DeveloperAdmin 查看组织资料页签
- **THEN** 「删除组织」按钮可见但禁用，悬停提示「需要 DeveloperOwner（当前 DeveloperAdmin）」

### Requirement: 登记小程序与 AppSecret 一次性展示
`apps_create` 页 MUST 以 `dev.apps.create` 登记小程序，成功后 SHALL 以 SecretRevealModal 一次性展示 `app_secret`：点遮罩或 Esc 不能关闭，复制并勾选「我已保存」后才能关闭，关闭后跳转 `apps_detail?tab=overview`（AC-APP-01）。同名 `3002` 与别名 `1001` SHALL 回填到字段。

#### Scenario: 登记成功
- **WHEN** DeveloperEditor 提交合法名称与别名
- **THEN** 弹出 SecretRevealModal 显示 `app_id` 与 `app_secret`，未勾选「我已保存」时关闭按钮不可用

#### Scenario: 名称重复
- **WHEN** `dev.apps.create` 返回 `3002`
- **THEN** 名称字段显示 `error.miniapp.name_taken`，其余输入保留

#### Scenario: Viewer 无登记入口
- **WHEN** DeveloperViewer 打开 `apps` 列表
- **THEN** 不显示「登记小程序」按钮，直接访问 `/apps/create` 显示 403

### Requirement: 小程序列表与概览
`apps` 页 MUST 按当前组织调用 `dev.apps.list` 并支持 `state`、`listing` 筛选，切换组织后列表重新加载。`apps_detail` 概览页签 SHALL 以 `dev.apps.get` 展示基本信息，编辑以 `dev.apps.update` 带 `expected_revision` 提交；删除小程序仅 DeveloperOwner 可执行，对其他角色禁用不隐藏。

#### Scenario: 切换组织
- **WHEN** 开发者在顶栏把当前组织从 A 切换到 B
- **THEN** 小程序列表以组织 B 重新请求，A 的数据不再显示

#### Scenario: 筛选无结果
- **WHEN** 按 `listing=delisted` 筛选且结果为 0
- **THEN** 显示当前筛选条件与「清除筛选」，不显示登记引导

### Requirement: 详情页签按读权限显示
`apps_detail` MUST 用 `?tab=` 切换页签，读方法不在 `buttons[]` 中的页签 SHALL 隐藏：`host-bindings` 页签只对持有 `dev.apps.host_bindings.list` 的角色（DevAdmin+）显示；DeveloperEditor / Viewer 直接访问 `?tab=host-bindings` MUST 显示 403 状态而不是发出请求。

#### Scenario: Editor 直接访问宿主绑定页签
- **WHEN** DeveloperEditor 打开 `/apps/detail/a1?tab=host-bindings`
- **THEN** 页签栏不含「宿主绑定」，内容区显示 403 状态，且没有 `dev.apps.host_bindings.list` 请求

### Requirement: 版本包浏览器预检
`versions_upload` 页 MUST 在提交前于浏览器内预检所选 zip：扩展名、大小（有 `dev.usage.get` 时取套餐 `max_total_pkg_mb`，否则取 40 MB 平台上限）、`main/app-config.json` 与 `main/logic.js` 存在、`project.config.json.appid` 等于 `app_id` 或 `app_alias`。任一项失败 SHALL 显示原因并禁用「开始上传」；服务端结果仍为准。上传入口仅在小程序 `state ∈ {draft, active}` 时可用。

#### Scenario: 缺少入口文件
- **WHEN** 开发者选择缺少 `main/logic.js` 的 zip
- **THEN** 预检结果把该项标为失败并说明缺失文件，「开始上传」按钮禁用

#### Scenario: appid 不一致
- **WHEN** 所选包的 `project.config.json.appid` 与当前小程序的 `app_id`、`app_alias` 都不同
- **THEN** 预检显示 appid 不一致并禁用上传

### Requirement: 单请求与分片上传
包 ≤ 20 MB 时 MUST 走 `dev.versions.upload` 单请求并显示百分比与速率；> 20 MB 时 MUST 走 `dev.versions.upload_sessions.create` → 按 `parts[]` PUT → `upload_sessions.complete{etags[]}`。同一次上传的重试 SHALL 复用同一 `request_id`（AC-VER-06/07）。24 小时内存在未完成会话时 MUST 显示续传横幅，续传前要求重新选择同一文件并比对 sha256，不一致或用户放弃时调用 `upload_sessions.abort`。

#### Scenario: 大包走分片
- **WHEN** 开发者上传 28 MB 的合法包
- **THEN** 页面调用 `dev.versions.upload_sessions.create`，按响应 `part_size` 并发 3 片上传，完成后调用 `complete`

#### Scenario: 刷新后续传
- **WHEN** 分片上传中途刷新页面后重新打开上传页
- **THEN** 显示续传横幅；重新选择同一文件且 sha256 一致时只上传未完成的分片

#### Scenario: 缺片完成
- **WHEN** `upload_sessions.complete` 返回 `1603`
- **THEN** 页面提示上传不完整并提供续传，不跳转版本详情

#### Scenario: 放弃续传
- **WHEN** 开发者在续传横幅点击「放弃」
- **THEN** 页面调用 `dev.versions.upload_sessions.abort`，横幅消失，本地会话记录被清除

### Requirement: 上传后校验与校验报告
上传响应 `{version_ref, state:'validating'}` 后 MUST 跳转 `versions_detail`，以 2 s 间隔轮询 `dev.versions.get`（最多 60 次）直到 `state ∈ {dev, invalid}`，轮询期间显示「校验中」提示。校验报告 SHALL 分组展示结构检查、appId、大小、静态扫描；`invalid` 时置顶 `violations` 并提供「重新上传」。上传错误 `3100/3101/3102/3105/1304` MUST 按 §11 状态呈现。

#### Scenario: 校验通过
- **WHEN** 轮询中 `dev.versions.get` 返回 `state=dev`
- **THEN** 「校验中」提示消失，校验报告展开，出现「提交审核」按钮（受按钮码门控）

#### Scenario: 校验失败
- **WHEN** 轮询返回 `state=invalid` 且 `violations` 含 `main/logic.js`
- **THEN** 报告顶部红色列出该违规，并显示「重新上传」按钮

#### Scenario: 包超过上限
- **WHEN** `dev.versions.upload` 返回 `3101`
- **THEN** 上传区显示 `error.package.too_large` 与大小对比，可重新选择文件

### Requirement: 提交审核
`dev` 状态的版本 MUST 提供「提交审核」（按钮码 `dev.versions.submit_review`，DevEditor+ 可见，其余隐藏），以 `expected_revision` 提交，成功后版本状态显示为 `tenant_review`。同小程序已有在审版本的 `3103`、声明能力超出套餐的 `3004` SHALL 显示对应错误文案并保持当前状态。

#### Scenario: 提审成功
- **WHEN** DeveloperEditor 对 `dev` 版本点击「提交审核」并确认
- **THEN** 版本状态标签变为 `labels.version_state.tenant_review`，「提交审核」按钮消失，出现「撤回」

#### Scenario: 已有版本在审
- **WHEN** `dev.versions.submit_review` 返回 `3103`
- **THEN** 显示 `error.version.state` 文案并说明同一小程序已有版本在审，版本仍为 `dev`

#### Scenario: Viewer 无提审按钮
- **WHEN** DeveloperViewer 查看 `dev` 状态版本
- **THEN** 不显示「提交审核」按钮

### Requirement: 版本列表、撤回与下载
`apps_detail?tab=versions` MUST 以 `dev.versions.list` 列出版本及状态标签，状态值经 `labels.version_state.*` 翻译，不直出枚举。审核中的版本 SHALL 提供「撤回」，调用 `dev.versions.withdraw`，成功后版本回到 `dev`（AC-REV-12）。「下载」只对持有 `dev.versions.download` 的角色显示，结果为短时签名 URL 的下载（AC-VER-08）。

#### Scenario: 撤回在审版本
- **WHEN** 提交人对 `tenant_review` 版本点击「撤回」并确认
- **THEN** 版本状态变为 `dev`，审核记录页签出现 `withdrawn` 记录

#### Scenario: Viewer 无下载
- **WHEN** DeveloperViewer 查看版本列表
- **THEN** 不显示「下载」与「撤回」按钮

### Requirement: 审核记录页签
`apps_detail?tab=reviews` 与 `versions_detail` MUST 以 `dev.reviews.get` 展示每一级审核的 `stage`、`decision`、`reason`、`decided_at`，SHALL NOT 显示审核员身份。被驳回的版本 MUST 突出显示驳回原因，并提示修改后上传新版本（`rejected` 为终态）。

#### Scenario: 查看驳回原因
- **WHEN** 版本被租户驳回后开发者打开审核记录
- **THEN** 时间线显示租户审核、驳回、原因全文与时间，不显示审核员姓名或账号

### Requirement: 发布与灰度
`apps_detail?tab=releases` MUST 以 `dev.releases.list` 展示 stable / candidate 槽、`listing` 与 `revision`。发布弹窗 SHALL 只列 `approved` 版本，比例滑块与数字输入联动，`ratio=100` 时提示旧 stable 将被替代；提交 `dev.releases.create{version_ref, ratio, note, expected_revision}`。`3300` MUST 在弹窗内列出 `details.gates[]`，`host_binding` 项跳转宿主绑定页签。调整比例以 `dev.releases.rollout` 提交，低于当前比例时 MUST 拦截并提示（`3303`）。

#### Scenario: 缺少宿主绑定
- **WHEN** 管理员发布 approved 版本，`dev.releases.create` 返回 `3300` 且 `gates` 含 `host_binding`
- **THEN** 弹窗内列出未通过的门禁，点击 `host_binding` 项跳转 `?tab=host-bindings`

#### Scenario: 灰度发布成功
- **WHEN** 门禁全部通过且以 `ratio=10` 发布
- **THEN** 概要条 candidate 槽显示该版本与 10%，版本状态显示 `gray`

#### Scenario: 降低比例被拦截
- **WHEN** 当前 candidate 比例为 50，用户把比例调到 30 并提交
- **THEN** 页面显示 `error.release.ratio` 文案，比例保持 50

### Requirement: 回滚与上下架
回滚 MUST 通过确认对话框选择目标版本（默认上一个 `superseded` stable）、提示「将铸造新 version_code」并输入小程序名称二次确认后提交 `dev.releases.rollback`；回滚为危险动作，对无权角色禁用不隐藏。下架 / 重新上架以 `dev.apps.delist/relist` 提交且原因必填；`listing ∈ {tenant_offline, platform_offline}` 时「重新上架」MUST 禁用并显示下架方与 `listing_reason`（AC-LST-02）。

#### Scenario: 租户下架后无法自行上架
- **WHEN** 小程序 `listing=tenant_offline`，管理员打开发布页签
- **THEN** 「重新上架」按钮禁用，旁边显示「租户已下架」与 `listing_reason`

#### Scenario: 名称确认不匹配
- **WHEN** 回滚对话框中输入的名称与小程序名称不一致
- **THEN** 「确认回滚」按钮保持禁用，不发出请求

### Requirement: 宿主绑定申请
`apps_detail?tab=host-bindings` MUST 以 `dev.apps.host_bindings.list` 展示每个绑定的宿主与状态（requested / approved / rejected / revoked），以 `dev.apps.host_bindings.request` 发起新申请。`rejected` / `revoked` 的宿主 SHALL 允许再次申请；`requested` 状态不得重复申请。

#### Scenario: 发起绑定申请
- **WHEN** DeveloperAdmin 选择宿主并提交申请
- **THEN** 列表新增该宿主，状态为 `labels.host_binding_state.requested`

#### Scenario: 已驳回重新申请
- **WHEN** 某宿主绑定状态为 `rejected`
- **THEN** 该行显示「重新申请」，点击后再次调用 `dev.apps.host_bindings.request`

### Requirement: 账号与 MFA 管理
`account` 页 MUST 以 `auth.user_info` 展示账号资料，支持 `auth.password.change` 修改口令，以及 `auth.mfa.enroll`（显示二维码与恢复码）→ `auth.mfa.verify` 启用 TOTP、`auth.mfa.disable` 关闭 TOTP。恢复码 SHALL 以一次性展示方式呈现，确认已保存后才能关闭。

#### Scenario: 启用 TOTP
- **WHEN** 开发者点击启用 MFA 并输入认证器中的 6 位码
- **THEN** 页面依次调用 `auth.mfa.enroll`、`auth.mfa.verify`，成功后 MFA 状态显示为已启用

### Requirement: 页面状态与错误页
开发者后台所有 MVP1 页面 MUST 使用共享状态组件呈现 loading、empty、no-results、可重试错误（`1003`/`1005`，保留旧数据并显示 `request_id`）、403（`1103`）、404（`1002`/`3000`/`3104`，不泄露资源是否属于其他组织）、`3901` 冲突与离线；离线时所有写按钮 SHALL 禁用。

#### Scenario: 他组织的版本
- **WHEN** 开发者打开不属于本人组织的 `/versions/detail/v9`，接口返回 `3104`
- **THEN** 显示 404 页，不提示该版本是否存在于其他组织

#### Scenario: 离线
- **WHEN** 浏览器离线
- **THEN** 顶部出现离线横幅，「提交审核」「发布」等写按钮全部禁用

### Requirement: 页面正文多语言
开发者后台 MVP1 页面的正文、表单标签、状态枚举与提示 MUST 使用 `page.*`、`labels.*`、`error.*` 词条，zh-CN / en-US / ja-JP 三种语言 key 集合相等；界面不得出现硬编码中文或 `MP` 品牌字样，对外名称一律为 Owl。

#### Scenario: 切换为英文
- **WHEN** 用户把语言切换为 en-US 后打开 `versions_upload`
- **THEN** 预检项、按钮与提示均显示英文，没有残留中文
