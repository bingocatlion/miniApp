# Spec Delta

## Purpose

定义 Owl 官网（`apps/website`）对访客可观察的页面行为：公开页面、租户申请、公告、合规页面，以及限流、离线、可访问性与多语言要求。

## ADDED Requirements

### Requirement: 隐私政策与服务条款页面
官网 MUST 提供可匿名访问的隐私政策页与服务条款页，两页均为常量路由、blank 布局，正文随当前语言（zh-CN / en-US / ja-JP）切换。官网带页脚的页面（我的授权 H5 除外）SHALL 在页脚提供两页的链接。两页 SHALL NOT 调用任何需要鉴权的接口。

#### Scenario: 页脚进入隐私政策
- **WHEN** 访客在首页点击页脚的“隐私政策”
- **THEN** 打开隐私政策页，且没有任何 `/api/v1/dev`、`/api/v1/tenant`、`/api/v1/admin` 请求

#### Scenario: 切换语言
- **WHEN** 访客在服务条款页把语言切换为 ja-JP
- **THEN** 标题与正文显示日语版本，页面不出现中文硬编码文本

### Requirement: 租户申请的同意勾选
租户申请表单 MUST 在提交按钮前显示“已阅读并同意《隐私政策》《服务条款》”勾选项，两处名称为指向对应页面的链接（新标签页打开，不丢失已填内容）。未勾选时提交 SHALL 被阻止且不发出 `public.tenant_applications.create` 请求，焦点移到勾选项并给出可被读屏读出的错误提示。

#### Scenario: 未勾选提交
- **WHEN** 访客填完全部必填字段但未勾选同意项并点击提交
- **THEN** 不发出 `public.tenant_applications.create` 请求，勾选项显示错误提示且获得焦点

#### Scenario: 查看条款不丢内容
- **WHEN** 访客在申请表单中点击《服务条款》链接后回到申请页
- **THEN** 已填写的字段保持不变

### Requirement: 官网限流倒计时
官网的申请提交与公告列表遇到 `1005 RateLimited` 时 MUST 显示限流提示与按 `Retry-After` 计算的倒计时；倒计时结束前申请提交按钮 SHALL 保持禁用，已填内容 SHALL 保留；倒计时结束后按钮恢复可用，公告列表提供重试。

#### Scenario: 申请被限流
- **WHEN** 提交申请返回 `1005` 且 `Retry-After: 42`
- **THEN** 显示 42 秒倒计时，提交按钮禁用，表单内容保留；42 秒后按钮恢复可用

### Requirement: 官网离线状态
`navigator.onLine` 为 false 时，官网 MUST 在顶部显示离线横幅，申请提交按钮 SHALL 禁用；公告列表保留上次已加载的数据。恢复联网后横幅消失，按钮恢复。

#### Scenario: 填表中断网
- **WHEN** 访客在申请页填写过程中网络断开
- **THEN** 顶部出现离线横幅，提交按钮禁用；网络恢复后横幅消失、按钮可用，已填内容保留

### Requirement: 官网可访问性与响应式
官网全部路由 MUST 满足 WCAG 2.1 AA：`@axe-core/playwright` 零 serious / critical 问题，全部交互可用键盘完成，状态不只用颜色表达。375 px 宽度下页面 SHALL NOT 出现横向滚动（宽表格只在自身容器内滚动）；我的授权 H5 在 360 px 宽度下可用。

#### Scenario: 窄屏无横向滚动
- **WHEN** 以 375 px 视口打开套餐页与申请页
- **THEN** `document.documentElement.scrollWidth` 不大于视口宽度，套餐对比表在自身容器内横向滚动

#### Scenario: axe 检查
- **WHEN** 对官网每个路由运行 axe 检查
- **THEN** 没有 serious 或 critical 级别问题
