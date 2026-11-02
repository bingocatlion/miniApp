# Spec Delta

## Purpose

定义 Owl 官网（`apps/website`）对外页面的可观察行为：租户入驻申请、套餐展示、首页与公告内容、语言切换和对外品牌，让潜在租户能从官网发起开通申请，并读到运营维护的平台信息。

## ADDED Requirements

### Requirement: 租户申请表单
官网 `apply` 页 MUST 提供与 `public.tenant_applications.create` 载荷一一对应的字段：`company`、`contact_name`、`contact_email`、`captcha` 必填，`contact_phone`、`plan_id`、`note` 可选。字段在失焦和提交时做前端校验，出错字段标红，焦点回到第一个错误项。提交期间按钮显示加载并防止重复提交，同一次提交的重试复用同一 `request_id`。

#### Scenario: 必填项缺失
- **WHEN** 访客未填写联系人邮箱就点击提交
- **THEN** 不发出请求，邮箱字段标红，焦点移到邮箱字段

#### Scenario: 重复点击提交
- **WHEN** 访客在请求返回前连续点击提交三次
- **THEN** 只发出一次 `POST /api/v1/public/tenant-applications`

#### Scenario: 从套餐页带入意向套餐
- **WHEN** 访客从套餐页 CTA 进入 `/apply?plan=standard`
- **THEN** 意向套餐字段预选 `standard`，访客仍可修改

### Requirement: 租户申请的结果与错误处理
提交成功后 `apply` 页 MUST 切换到结果视图，说明申请已提交、等待平台审核。服务端 `1001` 时 SHALL 把 `details.fields[]` 回填到对应字段；`1003` 时保留已填内容并显示可重试提示与 `request_id`；`1005` 时按 `Retry-After` 倒计时，到期前提交按钮禁用；离线时显示顶部横幅并禁用提交。

#### Scenario: 服务端字段校验失败
- **WHEN** 提交返回 `1001`，`details.fields=["contact_email","captcha"]`
- **THEN** 邮箱与验证码字段显示服务端错误，其余已填内容保留

#### Scenario: 申请被限流
- **WHEN** 提交返回 `1005`，`Retry-After: 3600`
- **THEN** 页面显示限流提示与倒计时，倒计时结束前提交按钮保持禁用

#### Scenario: 提交成功
- **WHEN** 提交返回 `code=0`
- **THEN** 表单被结果视图取代，结果视图说明申请已进入平台审核

#### Scenario: 网络断开
- **WHEN** `navigator.onLine` 变为 false
- **THEN** 页面顶部出现离线横幅，提交按钮禁用；恢复联网后按钮恢复可用

### Requirement: 套餐页引导申请
`pricing` 页 MUST 展示套餐对比，每个套餐的申请按钮 SHALL 跳到 `/apply?plan=<plan_id>`。页面 MUST 声明当前版本不提供在线支付与自助升级（D7），且不出现在线购买入口。套餐数据的来源以 W-04 的裁决为准。

#### Scenario: 选择套餐申请
- **WHEN** 访客在套餐页点击某个套餐的申请按钮
- **THEN** 浏览器进入 `/apply?plan=<该套餐 plan_id>`

#### Scenario: 无在线购买
- **WHEN** 访客浏览套餐页
- **THEN** 页面没有支付或升级按钮，并显示「当前版本不提供在线支付与自助升级」的说明

### Requirement: 公告列表
`announcements` 页 MUST 调用 `public.announcements.list` 分页展示公告，按 `published_at` 倒序，标题与正文按当前语言取 `title_i18n` / `body_i18n`，点击展开正文，不提供单独的详情路由。页面 SHALL 覆盖 loading（骨架，`aria-busy`）、empty、error（`1003` 保留上次数据并标注可能过期）、rate-limited（`1005` 倒计时）、offline 状态。

#### Scenario: 切换语言后公告随之切换
- **WHEN** 访客把语言从 zh-CN 切换到 ja-JP
- **THEN** 公告标题与正文改为 `title_i18n['ja-JP']` / `body_i18n['ja-JP']`

#### Scenario: 刷新失败保留旧数据
- **WHEN** 已显示第一页公告后，翻页请求返回 `1003`
- **THEN** 页面保留已显示的公告并标注「数据可能过期」，提供重试按钮

#### Scenario: 没有公告
- **WHEN** `public.announcements.list` 返回空列表
- **THEN** 页面显示空状态，而不是空白表格

### Requirement: 官网语言切换
官网顶栏的语言切换器 MUST 以 `public.locales.get` 返回的 `supported` 作为可选项。语言按 `?lang=` → 本地偏好 → 浏览器语言 → `zh-CN` 的顺序确定，切换后写入本地偏好。页面正文 MUST 使用词条 key，不得硬编码中文。

#### Scenario: URL 指定语言
- **WHEN** 访客打开 `/?lang=en-US`
- **THEN** 首页正文与导航以英文显示，并把 en-US 记为本地偏好

### Requirement: 官网对外品牌为 Owl
官网的页面标题、顶栏、页脚与结果页中的对外名称 MUST 为 Owl，构建产物的可见文案中 SHALL NOT 出现 `MP` 作为产品名。

#### Scenario: 页面标题
- **WHEN** 访客打开官网任一页面
- **THEN** `document.title` 含 `Owl`，且页面可见文本中没有把 `MP` 当作产品名
