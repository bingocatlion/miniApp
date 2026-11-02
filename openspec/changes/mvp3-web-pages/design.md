# Design

## Context

动机见 proposal.md。页面行为见 `specs/console/*/spec.md`。权威输入如下：
- `docs/product/frontend-dev-plan.md` §3.3（页面任务）和 §5.3（缺口）。
- `docs/detailed-design/frontend/consoles.md`：§5.2 按钮门控、§6.1–§6.5 路由树与读方法、§7.4 OAuth 客户端、§7.6 我的授权 H5、§9 i18n、§11 状态组件、§12 a11y。
- 原型：`docs/product/prototypes/{website,developer,tenant,operations}/`。
- `docs/contracts/catalog.json`、`docs/product/permissions.json`、`docs/contracts/error-codes.json`。
- `security/authn-authz.md` §6（密钥轮换）和 §7（step-up 清单），`services/mp-auth.md` §12–§13，`db/schema.md`（`scope_catalog`、`consent`、`signing_key`、`webhook_delivery`）。

现状与约束：
- 底座：f8 提供 console-sdk、`useList` / `useMutation`、`GatedButton` / `gateReason`、§11 状态组件、SecretRevealModal、1104 step-up、`useApprovalStore`、Playwright 框架。
- 页签框架：`apps_detail`（developer、tenant）和 `settings`（tenant）的页签框架由 `mvp1-web-pages` 建立；本 change 只新增页签模块。官网的语言代码和 i18n 底座由 `mvp2-web-pages` 定稿（W-14）。
- catalog 中本 MVP 的多数方法是 `x-loose`，请求体和响应体都未定型：`dev.oauth_client.*`、`dev.authorizations.*`、`dev.files.*`、`tenant.users.*`、`tenant.auth_policy.*`、`admin.scopes.*`、`open.authorizations.*`。`admin.signing_keys.rotate` 的请求体是 `null`。第 1 阶段必须把它们定型，否则 gen-sdk 无法产出 `rules.<methodId>` 和类型。
- 后端方法属于 MVP3 后端 change（待建）。后端未就绪的页面只能对 mock 开发，不能验收。
- 官网 H5 不打包 wasm，不使用 console-sdk（f8 D4：`createFlatRequest` 只留给 website）。

## Goals / Non-Goals

**Goals:**
- 第 1 阶段关闭 §5.3 的全部缺口和本 change 补充的 N3-xx，之后页面实现不再遇到契约空白。
- 开发者凭证与 Webhook 的 UI 拆成独立模块。D-02、D-03 的裁决只决定模块挂在哪个页签，不需要重写模块。
- MVP3-W 闸口一次通过 §4 的五项验收。

**Non-Goals:**
- SDK UI Kit 的同意页和原生登录页（W-09）。
- 授权中心的 issuer 列表和异常授权风控（O-G14）。
- 高危动作「禁用不隐藏」与 step-up 的全量补齐（MVP4 H4.1）。本 change 只覆盖自己新增的按钮。
- 第二审批动作集合的最终对齐（MVP4 H4.2）。O3.2 只消费 3902 结果。

## Decisions

### 技术决定

#### D1. H5 走独立的轻量请求实例，不使用 console-sdk
`account_authorizations` 使用 `@sa/axios` 的独立实例：baseURL 取 `VITE_OTHER_SERVICE_BASE_URL.open`，`Authorization` 取 `window.__mp.token`，没有刷新逻辑。3414 和 1102 只回调 `window.__mp.sessionExpired()`，之后的 token 刷新由 SDK 负责。页面入口先检测 `window.__mp`，检测不到就渲染 no-host，不初始化请求实例。
- 备选：复用 console-sdk 的 `public` surface。否决：H5 的 token 来自宿主注入，与控制台的会话模型（Bearer、单飞刷新）不同；而且官网禁止打包 wasm。

#### D2. 文档站作为 website 子工程独立构建
目录是 `web/apps/website/docs/`（VitePress，自带 `package.json`，加入 pnpm 工作区），构建产物输出到 `dist/docs/`，与 Vue 产物合并发布。Nginx 增加 `location /docs/ { try_files $uri $uri.html $uri/index.html /docs/404.html; }`。站内搜索用 VitePress 本地搜索。多语言路径和下载坐标按 W-13 裁决填写。
- 备选：单独一个 `apps/docs` 应用。否决：§6.4 把 docs 定义为 website 的路由，单独成应用会多一个部署单元和域名。

#### D3. 开发者凭证区拆成五个模块
`views/apps/detail/modules/` 下新增：
- `oauth-client.vue`：环境切换和配置表单；
- `secret-card.vue`：AppSecret 和 client_secret 共用，用 props 区分；
- `scope-request.vue`：已批准标签和申请对话框；
- `webhook-config.vue`：URL、事件和测试；
- `webhook-deliveries.vue`。

页签只负责组合这些模块。D-02、D-03 的裁决只改页签的组合清单，不改模块本身。

#### D4. step-up 与重发沿用 f8 管线
所有 1104 都交给 f8 的 step-up 处理器：弹出 TOTP，通过后由 `useMutation` 用同一个 `request_id` 重发。页面不自建 TOTP 对话框。哪些动作必须 step-up 以服务端返回为准，前端不维护清单。这样 T-31（MVP2 裁决的 `tenant.auth_policy.update` 是否需要 step-up）无论结论如何，前端都不用改代码。

#### D5. 授权策略单独成表单，保存路径独立
`settings/modules/auth-policy.vue` 有自己的 `useList(tenant.auth_policy.get)` 和 `useMutation(tenant.auth_policy.update)`，自己维护 `expected_revision`，不参与其他页签共用的 settings 表单。单元测试断言 `tenant.settings.update` 的请求体里没有授权策略字段。

#### D6. 3902 的待审批结果走 f8 的 `useApprovalStore`
紧急轮换返回 3902 后，把 `approval_id` 推入 store，由顶栏徽标显示，并按 f8 的方式轮询。页面不自己轮询。这个行为不依赖 O-C04 的结论：permissions.json 是否标记 `secondApprover` 都不影响页面，页面只看服务端返回码。

#### D7. mock 先行，真实后端验收
第 2–5 周在 `web/e2e/mock-server` 中扩充 MVP3 方法的 fixture。请求体和响应体以第 1 阶段定型后的 catalog 为准。H5 的 E2E 用 Playwright `addInitScript` 注入 `window.__mp`，用一个 spy 记录 `sessionExpired` 的调用次数。第 6 周起，E2E 只对 MVP3 后端测试实例运行。

#### D8. i18n 命名空间
本 change 新增以下 i18n key：
- `page.oauth_client.*`、`page.webhooks.*`、`page.app_authorizations.*`、`page.app_files.*`、`page.capabilities.*`、`page.auth_policy.*`、`page.end_users.*`、`page.oauth_scopes.*`、`page.signing_keys.*`、`page.account_authorizations.*`；
- `labels.webhook_delivery_state.*`、`labels.signing_key_state.*`、`labels.end_user_state.*`、`labels.auth_tier.*`。

scope 的标题不进前端词典，按当前语言取服务端返回的 `title_i18n`，因为 scope 目录由运营动态维护。文档站正文不进 `@mp/web-locales`，由 VitePress 的多语言目录维护。

### 缺口裁决（第 1 阶段关闭；标「待确认」的需契约负责人确认后再写入 catalog 和 permissions.json）

plan §5.3 没有给出建议裁决方向。下列方向由本 change 提出，全部标为待确认。

| 编号 | 问题 | 建议裁决 | 状态 |
|---|---|---|---|
| D-02 | `dev.apps.capabilities.request` 的权限是 Editor+，但入口在 Admin+ 才能看到的 credentials 页签 | 申请入口（`scope-request.vue`）挂在 overview 页签，Editor 及以上可见。credentials 页签只读展示已批准的 scope，并链接到 overview。修正 consoles §7.4 的 scope 行 | 待确认 |
| D-03 | Webhook 内容在 credentials 和 webhooks 两个页签重叠 | 采用原型的做法：`webhook_url`、事件和测试放在 credentials（与 OAuth 客户端一起提交 `dev.oauth_client.update`）；投递记录、重投和测试 ping 放在 webhooks 页签。修正 consoles §7.4 的 Webhook 行 | 待确认 |
| W-08 | 架构 V 节要求「最近使用」和一键撤销全部，§7.6 和 catalog 都没有 | v1 按 §7.6 和 catalog 做，只支持单项撤销，不做「最近使用」，同步修正架构 V 节。`open.authorizations.list` 的响应定型为 `{id, app{name, icon_url}, scopes[{scope, title}], granted_at}`，`title` 按 `Accept-Language` 本地化（`consent.last_used_at` 已存在，留待后续版本） | 待确认 |
| W-09 | 同意页的归属 | 同意页归 SDK UI Kit 原生页面（架构 V 节），官网不设路由。原型的 `consent.html` 保留为参考稿，移交给 SDK UI Kit 的 change | 已定（文档已规定） |
| W-10 | H5 是否套用租户品牌或宿主换肤 | H5 不调用 `public.tenant_branding.get`，保持 `VITE_MP_BRANDING=N`。使用中性主题并跟随 `prefers-color-scheme`，不显示 Owl Logo，只在页脚显示「由 Owl 提供」。宿主换肤留给 SDK UI Kit | 待确认 |
| W-11 | H5 离线缓存的存放位置和失效时间 | 只在内存中保留本次页面会话最近一次成功的列表，不落 localStorage（token 由宿主注入，持久化有跨用户泄露风险）。收到 3414 或 1102 时清空 | 待确认 |
| W-13 | 下载地址、包坐标、CLI 说明、文档站多语言路径和搜索 | 由 SDK、CLI 负责人提供坐标，写入文档站配置 `downloads.json`；没有坐标的条目禁用。多语言路径：`/docs/`（zh-CN）、`/docs/en-US/`、`/docs/ja-JP/`。MVP3 交付 zh-CN 全文，en-US 和 ja-JP 至少交付导航和宿主接入快速开始。站内搜索用 VitePress 本地搜索。在 consoles §2 补上 `VITE_MP_DOCS_URL` 的 website 值 | 待确认（坐标需外部提供） |
| T-09 | 能力申请与审核的关系；Reviewer 不能裁决 | 能力裁决独立于版本审核：审核通过不代表批准能力，发布门禁 `capabilities_approved` 单独判定。裁决只授予 Owner / Admin。审核工作台只对 Reviewer 显示「有待裁决的能力申请」文字提示，不提供跳转。补充：`tenant.apps.get` 的响应增加 `capability_requests[{id, capabilities[], scopes[], purpose, requested_by, requested_at, state}]`，作为能力申请页签的读取来源（N3-03） | 待确认 |
| T-22 | 能否部分批准；驳回是否需要原因、是否通知开发者 | 允许部分批准：`capabilities[]` 和 `scopes[]` 只列本次裁决的项。载荷增加 `reason?`，`decision=reject` 时必填，长度 5–500 字。裁决结果通过站内信通知开发者 | 待确认 |
| T-23 | 封禁和解封的载荷；列表字段与主标识；PII 展示；撤销是否需要原因 | `ban{reason, until?}`（reason 5–500 字必填；不填 `until` 表示永久），`unban{}`。主标识显示 `mp_usr_`，openid 按小程序展开在详情页。手机号和邮箱按 authn-authz §8 脱敏（例如 `138****5678`），列表不显示明文。撤销授权不需要原因 | 待确认 |
| T-32 | 字段名是 `user_source_default` 还是 `auth_policy.user_source` | API 字段统一用 catalog 的 `user_source_default`（取值 `host`、`native`），存储列沿用 `auth_policy.user_source`，在 mp-saas §5 补充映射说明 | 待确认 |
| T-36 | 租户面没有读取可禁用 scope 目录的方法 | `tenant.auth_policy.get` 的响应增加 `disableable_scopes[{scope, title_i18n}]`，取自 `scope_catalog.tenant_disableable=true` 且未弃用的 scope。不新增方法 | 待确认 |
| O-C23 | 签名算法是 RS256 还是 ES256 | v1 只支持 RS256（mp-auth §3 和 §12、schema 默认值），修正 authn-authz §6。页面显示服务端返回的 `alg`，不写死 | 待确认 |
| O-G18 | 不带 emergency 的常规轮换做什么、是否带租户参数 | 载荷定为 `rotate{emergency: bool, tenant_ref?, reason}`。`emergency=false` 表示立即生成新的 `next` 并发布到 JWKS，不切换 current（切换仍由 worker 在满 7 天后执行）。`tenant_ref` 缺省表示平台默认密钥 | 待确认 |
| O-G30 | 弃用的 scope 能否恢复 | v1 不可逆：`deprecate` 后 `update` 不能改回，页面不提供恢复操作。确认框文案说明不可恢复 | 待确认 |
| O-G14 | issuer 列表和异常授权风控没有 API 和路由 | 不在 MVP3 范围，见 Open Questions | 未决（不阻塞） |

### 本 change 补充的缺口（第 1 阶段一并关闭）

| 编号 | 问题 | 建议裁决 |
|---|---|---|
| N3-01 | consoles §7.4 规定 Webhook 事件目录来自 `open.authorizations.webhook_events`，但该方法在 catalog 中 `http=null`，没有路由，前端无法调用 | 由 gen-sdk 把事件目录生成为静态枚举 `webhook-events.ts`，取值和 i18n key 都由它产出；修正 consoles §7.4 |
| N3-02 | 连续 50 次失败后 Webhook 变为 `disabled`（AC-OAC-05），但没有定义如何重新启用，也没有定义 `dev.oauth_client.get` 是否返回 Webhook 状态 | `dev.oauth_client.get` 的响应增加 `webhook_state`（`enabled`、`disabled`）。保存配置或测试成功后自动恢复为 `enabled` |
| N3-03 | 租户能力申请页签没有读取来源 | 并入 T-09 的裁决（`tenant.apps.get.capability_requests[]`） |
| N3-04 | `scope_catalog` 有 `revision` 列，但 `admin.scopes.update` 在 catalog 中是 `revisioned=false` | 改为 `revisioned=true`，编辑时带 `expected_revision`，3901 按冲突状态处理 |

### 依赖其他 change 的裁决

- `mvp1-web-pages` 的 O-C22（PlatformAdmin 是否拥有 PlatformOps 的方法）决定 `oauth_keys` 的菜单下发给哪些角色。spec 按 permissions.json 计算，不写死角色。
- `mvp2-web-pages` 的 O-C04（紧急轮换是否列入第二审批）、T-31（`tenant.auth_policy.update` 是否需要 step-up）、W-14（语言代码）。按 D4 和 D6，前两项不影响前端代码，只影响 E2E 的预期返回码。

## Risks / Trade-offs

- [MVP3 后端 change 尚未创建，`x-loose` 方法迟迟不能定型] → 第 1 阶段先在 catalog 中写定请求体和响应体，再重新生成 SDK；页面先对 mock 开发。后端到位前不进入第 7 阶段验收。
- [待确认项被推翻，例如 D-02 改为只给 Admin+] → 凭证区按 D3 拆成模块，改动只涉及页签组合和 E2E 角色矩阵，spec 只需改对应需求。
- [W-13 的下载坐标迟迟不到] → 下载条目保持禁用，文档站其他内容照常交付。MVP3-W 只检查「没有虚构链接」，不要求坐标齐全。
- [H5 只把缓存放在内存，WebView 重开后离线时没有数据] → 显示离线空状态和横幅。这是为避免持久化用户授权数据而做的取舍，在 W-11 中写明。
- [scope 标题来自服务端 `title_i18n`，某个语言缺失] → 回退到 zh-CN 标题，再不行就显示 scope 名，并在开发构建中打印警告。O3.1 的表单要求三种语言都填写。
- [签名密钥紧急轮换误操作] → 危险按钮禁用不隐藏，要求填写原因并 step-up，再经第二审批；页面不提供任何直接切换 current 的入口。

## Migration Plan

这是新增页面，没有数据迁移。上线顺序：
1. 第 1 阶段：契约裁决与 SDK 再生成。
2. 页面实现：官网、开发者、租户、运营四条线并行。
3. 新路由的菜单种子随后端 MVP3 change 同批发布。
4. Nginx 增加 `/docs/` 挂载。
5. MVP3-W 闸口。

回滚方式：切回上一版静态产物，并移除新路由的菜单种子，旧菜单不受影响。H5 是独立路由，回滚只影响 SDK UI Kit 的「我的授权」入口，回滚期间该入口显示 404，需要与 SDK UI Kit 发布协同。

## Open Questions

- O-G14：架构 K 节的 issuer 列表和异常授权风控。目前没有 API 和路由，不影响本 change 的页面。建议移入 MVP4 或之后的授权中心运维 change，届时另增路由。
- 文档站正文（五个分区的文章）由谁撰写、何时交稿。本 change 只交付文档站的框架、导航、宿主接入快速开始，以及从架构文档 T、V、Z 节整理的首批文章；其余文章按内容负责人的排期补充，不影响页面结构。
