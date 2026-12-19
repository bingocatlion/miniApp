# Spec Delta

## Purpose

定义开发者平台、租户管理平台、运营后台与官网四个前端应用共用底座的可观察行为：路由模式与动态菜单、登录与退出、按钮权限码、错误码处理、多语言与租户覆盖词条、租户品牌注入，使 MVP 期间前端只需新增页面。

## ADDED Requirements

### Requirement: 四应用独立构建与依赖方向
`web/apps/{developer,tenant,operations,website}` MUST 各自独立启动与构建，彼此之间 SHALL NOT 相互 import；依赖方向只允许 `apps/* → packages/console-sdk-adapter → @mp/console-sdk` 与 `apps/* → packages/shared → packages/locales`。每个控制台应用只打包自己面的 SDK 产物，官网不打包 wasm。

#### Scenario: 跨应用引用被阻断
- **WHEN** 合并请求在 `apps/tenant` 中 import `apps/developer` 的模块
- **THEN** CI 的依赖检查步骤失败并阻断合并

#### Scenario: 骨架可启动
- **WHEN** 在 `web/` 执行 `pnpm -r --filter './apps/*' build` 后分别启动四个应用
- **THEN** 四个应用都能打开登录页（官网为首页），控制台无运行期报错

### Requirement: 路由模式
开发者、租户、运营三个控制台 MUST 使用 `dynamic` 路由模式，菜单来自 `auth.menu`；官网 MUST 使用 `static` 模式且全部为常量路由。常量路由（`login`、`403`、`404`、`500`、`iframe-page`，开发者另有 `invites-accept`、`verify-email`）SHALL 由本地路由表直接提供，不请求后端。

#### Scenario: 常量路由不请求后端
- **WHEN** 未登录用户直接访问开发者平台 `/404`
- **THEN** 页面渲染 404，且无任何 `/menu/user` 请求

### Requirement: 动态菜单适配
后端菜单树 MUST 转换为 elegant-router 的 `{routes, home}` 形状：`route_name→name`、`route_path→path`；一级叶子 `component` 补为 `layout.base$view.<name>`、父级为 `layout.base`、子叶为 `view.<name>`；`i18n_key`、`icon`、`order`、`hide_in_menu`、`keep_alive`、`roles`、`constant` 映射到 `meta`；响应缺 `home` 时取 `auth.user_info.home_path` 去掉前导 `/`。

#### Scenario: 一级叶子补全布局
- **WHEN** 菜单返回一级节点 `{route_name:'apps', component:'view.apps'}`
- **THEN** 生成的路由 `component` 为 `layout.base$view.apps`

#### Scenario: home 缺省
- **WHEN** 菜单响应无 `home`，`auth.user_info.home_path='/apps'`
- **THEN** 路由 home 为 `apps`

### Requirement: 路由 key 与菜单种子一致
每个控制台 `src/router/elegant/routes.ts` 的路由 key 集合 MUST 等于后端 `<app>_menu_seeds.json` 的 key 集合，使 `static` 与 `dynamic` 两种模式路由 key 一致；不一致时 CI SHALL 失败。

#### Scenario: 新增页面未加种子
- **WHEN** 开发者平台新增 `views/search/index.vue` 而菜单种子无 `search`
- **THEN** CI 的菜单种子比对步骤失败并列出 `search`

### Requirement: 登录与 MFA 挑战
登录 MUST 以 `auth.login{username, password, captcha?, totp?}` 完成，成功后把 `access_token` / `refresh_token` 映射为 soybean 的 `token` / `refreshToken`、`expires_in` 存为本地到期时间，并调用 `auth.user_info` 与 `auth.menu`；返回 `1104 MfaRequired` 时 SHALL 保留 `details.challenge_id` 并切换到登录页 `totp` 子模块。

#### Scenario: 需 TOTP
- **WHEN** 已启用 TOTP 的运营账号只提交用户名口令
- **THEN** 登录页切换到 `totp` 子模块，提交 6 位码后进入首页并加载动态菜单

#### Scenario: 登录后语言
- **WHEN** 登录成功且 `auth.user_info.locale='ja-JP'`
- **THEN** 界面语言切换为日语

### Requirement: MFA 受限会话引导
登录成功但会话处于 MFA 受限状态（`auth.menu` 返回 `1103` 且 `auth.user_info` 可用）时，控制台 MUST 不显示 403 页，而是进入登录页内的 MFA 登记流程（`auth.mfa.enroll` → `auth.mfa.verify`），校验成功后重新加载菜单。

#### Scenario: 运营账号首次登录未登记 TOTP
- **WHEN** 未启用 TOTP 的运营账号登录，`auth.menu` 返回 `1103`
- **THEN** 页面显示 TOTP 二维码与恢复码，`auth.mfa.verify` 成功后进入首页且菜单非空

### Requirement: 退出登录与登出码
主动退出 MUST 先调用一次 `auth.logout`，失败不阻塞随后的本地 `resetStore()`。后端错误码处理 SHALL 为：`1102` 静默登出；`1200`、`1301`、`1303` 弹出错误对话框后登出（同一消息去重）；`1101` 不到达页面层（由 SDK 刷新重放，刷新失败按 1102 处理）；`1100` 永不触发登出。

#### Scenario: 1100 不登出
- **WHEN** 已登录的控制台收到 SDK 登录请求的 `1100`（用户名或口令错误）
- **THEN** 页面显示错误提示，用户仍处于登录状态

#### Scenario: 修改口令时旧口令错误
- **WHEN** 已登录用户在修改口令请求中输入错误的旧口令，服务端返回 `1203`
- **THEN** 页面显示口令错误，保留当前会话

#### Scenario: 租户被封禁
- **WHEN** 已登录租户人员的任一请求返回 `1301`
- **THEN** 弹出对话框，确认后清空登录态并跳转登录页

#### Scenario: 跨面 token
- **WHEN** 租户面 token 被用于开发者平台请求并得到 `1102`
- **THEN** 开发者平台静默登出，无错误弹窗，无其他副作用请求（CS-04、CS-13）

### Requirement: 按钮权限码
按钮码 MUST 等于 catalog 方法 ID，`hasAuth(code)` 读取 `auth.user_info.buttons[]`；所有 mutation 按钮 SHALL 门控：普通动作无权限时隐藏，危险动作（删除、吊销、封禁、强制下架、回滚、轮换密钥）无权限时禁用并以 `title` 显示所需角色。读方法不在 `buttons[]` 中的 tab、卡片、表格 SHALL 隐藏。页面 MUST 引用生成的权限码常量而非字面量。

开发者组织内控件 MUST 使用资源所属组织的 `org_ref`，以服务端按钮码和 `auth.user_info.orgs[].my_role` 对应的 catalog 权限共同判定。组织不存在或角色无法识别时 MUST 拒绝该组织的操作。

#### Scenario: 同一账号拥有不同组织角色
- **WHEN** 同一开发者在甲组织是 Owner，在乙组织是 Viewer，账号级 `buttons[]` 包含编辑和轮换密钥
- **THEN** 在甲组织启用这两个动作，在乙组织隐藏编辑并禁用轮换密钥，提示中的当前角色为 `DeveloperViewer`

#### Scenario: 无权限的危险动作
- **WHEN** `DeveloperEditor` 打开含“轮换密钥”按钮的页面，`buttons[]` 不含 `dev.apps.secret.rotate`
- **THEN** 按钮可见但禁用，`title` 为“需要 DeveloperAdmin（当前 DeveloperEditor）”（CS-11）

#### Scenario: 字面量权限码
- **WHEN** 页面代码写入 `hasAuth('dev.releases.create')` 字面量
- **THEN** lint 规则 `mp/no-literal-perm-code` 报错

### Requirement: 前端门禁开关
构建变量 `VITE_MP_UI_GATES=N` 时 `hasAuth` MUST 恒为真，仅用于验证服务端门禁的测试构建；生产构建 SHALL 断言 `VITE_MP_UI_GATES=Y`。

#### Scenario: 关闭前端门禁
- **WHEN** 以 `VITE_MP_UI_GATES=N` 构建的测试版中，无权限用户点击 mutation 按钮
- **THEN** 请求发出且服务端返回 `1103`，页面显示 403 类错误提示（J09）

#### Scenario: 生产构建误配
- **WHEN** 生产构建的环境变量为 `VITE_MP_UI_GATES=N`
- **THEN** CI 构建失败

### Requirement: 多语言词条
控制台与官网 MUST 提供 zh-CN、en-US、ja-JP 三种语言，三语 key 集合相等；`error.<key>` MUST 覆盖错误码词典全部码与 SDK 9000–9099 段的 `sdk.*` key；语言优先级为 `?lang=` → `userInfo.locale` → 浏览器 → 租户默认 → `zh-CN`。错误提示 SHALL 取 `error_key` 查词条，不显示后端 `message`。

#### Scenario: 缺少日语词条
- **WHEN** 新增 `page.apps.title` 仅有中英文
- **THEN** 契约测试“三语 key 集合相等”失败

#### Scenario: 错误文案来源
- **WHEN** 请求返回 `{code:1304, error_key:'error.tenant.quota_exceeded', message:'quota exceeded'}`
- **THEN** 提示文案为当前语言的 `error.tenant.quota_exceeded` 词条

### Requirement: 租户覆盖词条
租户管理平台登录后 MUST 比较 `auth.user_info.i18n_override_etag` 与本地缓存的 etag，不同时调用 `tenant.i18n_overrides.list` 并合并词条；覆盖只允许 `page.*`、`labels.*`，`error.*` SHALL NOT 被覆盖。开发者平台与运营后台不加载租户覆盖。

#### Scenario: etag 未变不请求
- **WHEN** 登录时 `i18n_override_etag` 等于本地缓存值
- **THEN** 不发出 `tenant.i18n_overrides.list` 请求

#### Scenario: 拒绝覆盖错误文案
- **WHEN** 覆盖词条包含 `error.tenant.quota_exceeded`
- **THEN** 该条不生效，界面仍显示内置文案

### Requirement: 租户品牌注入
租户管理平台在路由初始化前 MUST 调用 `public.tenant_branding.get?domain=<hostname>`，成功后注入 `primary_color`（NaiveUI `themeOverrides` 派生色）、`name`（文档标题）、`logo_url`（图标与 Logo）与可选语言 `locales[]`；连续失败 3 次时使用默认品牌并显示警告条，不阻塞登录；返回 `1300` 时显示“域名未绑定租户”页。主色与文字对比度不足 4.5:1 时 SHALL 自动选择深或浅文字。

#### Scenario: 自定义品牌
- **WHEN** 以已绑定域名访问，品牌返回 `primary_color='#0a7cff'`、`name='Acme'`
- **THEN** 登录页主色为 `#0a7cff`，`document.title` 为 `Acme`（J06）

#### Scenario: 品牌接口不可用
- **WHEN** 品牌接口连续 3 次超时
- **THEN** 登录页以默认品牌渲染并显示警告条，用户可以正常登录

### Requirement: 运营后台租户上下文
运营后台 MUST 提供顶栏租户切换器，选择或清空租户时调用 SDK `setTenant(tenantRef | null)`、重置路由缓存并持久化到本地；之后的管理面请求按所选租户携带 `X-Tenant-Id`。

#### Scenario: 切换租户
- **WHEN** 运营人员在切换器选择租户 T1
- **THEN** 之后的 `admin.*` 请求头含 `X-Tenant-Id: T1`，刷新页面后仍为 T1

### Requirement: 契约版本提示
每个控制台构建 MUST 写入 `contract_release_id`，运行时与 `GET /api/v1/version` 返回值比较，不一致时显示“控制台版本过旧”横幅，不阻断使用。

#### Scenario: 版本不一致
- **WHEN** 服务端返回的 `contract_release_id` 与构建值不同
- **THEN** 页面顶部出现版本过旧横幅

### Requirement: 官网骨架
官网 MUST 提供 `home`、`pricing`、`apply`、`announcements`、`account_authorizations`、`404` 常量路由骨架，以 `@sa/axios` 调用 `/api/v1/public` 接口，不加载 `@mp/console-sdk` 的 wasm。

#### Scenario: 官网无 wasm
- **WHEN** 打开官网首页并记录网络请求
- **THEN** 无任何 `.wasm` 资源请求
