# Tasks

> 依赖说明：
> - 本 change 的页面任务全部建立在 `f8-console-foundation`、`mvp1-web-pages`（页签框架、Owl 品牌）、`mvp2-web-pages`（官网 i18n、语言代码 W-14）之上。
> - 后端方法来自 MVP3 后端 change（待建），下文写作「依赖：MVP3 后端 `<方法>`（后端 change 待建）」。后端未就绪时只能对 mock 开发，不能验收。

## 1. 契约裁决与 SDK 再生成（第 1–2 周，FE + 契约负责人）

- [ ] 1.1 裁决 D-02、D-03（design「缺口裁决」）：scope 申请入口挂 overview 页签；credentials 页签放 Webhook 配置与测试，webhooks 页签放投递记录与重投。修改 `docs/detailed-design/frontend/consoles.md` §6.1 和 §7.4，并在 `docs/product/prototypes/developer/README.md` §6 第 2、3 条标注裁决结果；验证：评审记录有契约负责人的确认，consoles §7.4 不再同时把 scope 申请和投递记录放在 credentials
- [ ] 1.2 裁决 W-08、W-09、W-10、W-11：W-08：v1 只支持单项撤销，定型 `open.authorizations.list` 的响应体；W-09：同意页归 SDK UI Kit；W-10：H5 用中性主题，不注入品牌；W-11：H5 只在内存中缓存。修改 `docs/contracts/catalog.json`（`open.authorizations.list` 去掉 `x-loose`）、架构 V 节、consoles §7.6 和 `prototypes/website/README.md` §4；验证：catalog 中 `open.authorizations.list` 的 response_schema 含 `scopes[{scope,title}]`，consoles §7.6 写明缓存与品牌规则

- [ ] 1.3 裁决 W-13：向 SDK、CLI 负责人收集 Android、iOS、HarmonyOS、Web 宿主 SDK，`mp-cli`，`@mp/server-sdk` 的下载地址或包坐标，以及 `mp-cli` 的安装与登录说明；确定文档站的多语言路径和本地搜索；在 consoles §2 补上 website 的 `VITE_MP_DOCS_URL` 值；验证：`web/apps/website/docs/.vitepress/downloads.json` 的字段规格写进 design 或 consoles，缺坐标的条目在评审记录中逐项列出负责人
- [ ] 1.4 裁决 T-09、T-22、N3-03：能力裁决独立于审核；允许部分批准，驳回时 `reason` 必填（5–500 字）；`tenant.apps.get` 增加 `capability_requests[]`；Reviewer 在工作台只看到文字提示。修改 catalog（`tenant.apps.capabilities.decide`、`tenant.apps.get`）、mp-review §5、`prototypes/tenant/README.md` §7；验证：catalog 载荷含 `reason?`，`tenant.apps.get` 的 response_schema 含 `capability_requests`

- [ ] 1.5 裁决 T-23：`tenant.users.ban{reason, until?}`、`unban{}`；`tenant.users.list/get` 的字段与主标识 `mp_usr_`；手机号和邮箱按 authn-authz §8 脱敏；撤销授权不需要原因。修改 catalog 和 authn-authz §8；验证：catalog 中 `tenant.users.*` 不再有 `x-loose`，脱敏规则有示例
- [ ] 1.6 裁决 T-32、T-36：API 字段名统一为 `user_source_default`；`tenant.auth_policy.get` 返回 `disableable_scopes[]`。修改 catalog（`tenant.auth_policy.get/update` 定型）和 mp-saas §5（补字段映射）；验证：catalog、consoles §6.2、mp-saas §5 三处字段名一致
- [ ] 1.7 裁决 O-C23、O-G18、O-G30，并记录 O-G14：O-C23：签名算法 v1 只用 RS256，修正 authn-authz §6；O-G18：`admin.signing_keys.rotate{emergency, tenant_ref?, reason}` 定型；O-G30：弃用 scope 不可逆，写入 mp-auth §13；O-G14：移出 MVP3，记入 `prototypes/operations/README.md` §7。验证：catalog 中 `admin.signing_keys.rotate` 的 request_schema 不为 null；authn-authz §6 与 mp-auth §3 的算法一致

- [ ] 1.8 裁决 N3-01、N3-02、N3-04：N3-01：gen-sdk 产出 Webhook 事件静态枚举，修正 consoles §7.4；N3-02：`dev.oauth_client.get` 增加 `webhook_state`，并写明恢复规则；N3-04：`admin.scopes.update` 改为 `revisioned=true`。修改 catalog 和 `scripts/gen-sdk.mjs` 的输入；验证：`gen-sdk.mjs` 产出 `webhook-events.ts`，契约测试断言其与 mp-notify 的事件目录相等

- [ ] 1.9 确认其他 change 的裁决已关闭：O-C22（`mvp1-web-pages`）、O-C04、T-31、W-14（`mvp2-web-pages`）。把结论对 MVP3 页面和 E2E 预期码的影响记入 design「依赖其他 change 的裁决」；依赖：`mvp1-web-pages` 任务 1.x、`mvp2-web-pages` 任务 1.x；验证：design 中四项都标明结论和来源
- [ ] 1.10 依据 1.1–1.8 更新 `docs/contracts/catalog.json` 和 `docs/product/permissions.json`，重新生成 console-sdk、`perm-codes.ts`、`rules.<methodId>` 和 `error.*` key 清单；验证：`gen-sdk.mjs --check` 通过；对本 change 用到的方法，`sdk.management.dev.oauth_client.update`、`tenant.auth_policy.update`、`admin.signing_keys.rotate` 等的 TS 类型不再是 `unknown`
- [ ] 1.11 更新路由 key 清单 `web/apps/{tenant,operations}/menu-keys.json`（tenant：`users`、`users_detail`；operations：`oauth_scopes`、`oauth_keys`），交给 MVP3 后端 change 的菜单种子；developer 的 `docs` 若在 F 期已登记则只核对；验证：`check-menu-seed` 在种子 PR 合入后通过
- [ ] 1.12 在 `web/e2e/mock-server` 中按 1.10 的 catalog 扩充 MVP3 方法的 fixture（含 1104、3412、3414、3901、3902、1304 auth_tier 等错误样本），并提供 `window.__mp` 注入脚本；验证：`curl` 各新端点返回信封 `code=0`，错误样本可以通过查询参数触发

## 2. 官网（第 2–6 周，FE）

- [ ] 2.1 W3.1 建立 VitePress 子工程 `web/apps/website/docs/`（加入 pnpm 工作区），构建产物输出到 `dist/docs/`，与 Vue 产物合并；在 `deploy/nginx/website.conf` 增加 `/docs/` 的 `try_files`；依赖：1.3；验证：Playwright 打开 `/docs/` 和 `/docs/host/quickstart` 后刷新，都返回文章页；网络记录中无 `.wasm` 和 `/api/v1/*` 请求
- [ ] 2.2 W3.1 文档站信息架构：首页五个分区（宿主接入、小程序开发、CLI、API、审核规范）、左侧导航、本页目录、本地搜索；首批文章（宿主接入快速开始，以及从架构 T、V、Z 节整理的内容）；dimina 外链；验证：Playwright 点击每个分区入口都能进入首篇文章；`vitepress build` 不报死链
- [ ] 2.3 W3.1 下载区：读取 `downloads.json`，只有带坐标的条目渲染为链接，其余禁用并显示「即将提供」；依赖：1.3；验证：vitest 用缺坐标的 fixture 断言页面中没有该条目的 `href`
- [ ] 2.4 W3.1 文档站多语言与品牌：按 1.3 的路径配置 en-US 和 ja-JP 的 locales，至少翻译导航和宿主接入快速开始；站点标题、页眉、页脚统一为 Owl；验证：三种语言的导航 key 齐全；构建产物的界面文字中没有 `MP` 产品名（排除 `mp-cli` 等技术标识的扫描通过）
- [ ] 2.5 W3.2 `views/account/authorizations` 的入口与请求实例（design D1）：检测 `window.__mp`，检测不到时渲染 no-host；用 `@sa/axios` 实例访问 open 面；依赖：MVP3 后端 `open.users.me`、`open.authorizations.list`（后端 change 待建）；验证：Playwright 在不注入 `window.__mp` 时显示「请在宿主 App 内打开」，且没有 `/v1/open` 请求；注入后请求头带 Bearer
- [ ] 2.6 W3.2 列表与撤销：用 `open.users.me` 显示昵称和头像；列表项显示图标、名称、scope 标题、授权时间；撤销只需确认（窄屏用底部弹层），成功后移除该项并 Toast，全部撤完进入空状态；依赖：1.2，MVP3 后端 `open.authorizations.revoke`（后端 change 待建）；验证：Playwright 撤销后列表少一项，且只发出一次 DELETE；取消时没有请求
- [ ] 2.7 W3.2 状态：loading（`aria-busy`）、empty、1003 可重试（显示 `request_id`）、1005 倒计时、离线（内存中的最近一次列表 + 横幅 + 撤销禁用）、3414 和 1102（提示并调用一次 `sessionExpired()`，不重试）；验证：Playwright 对 mock 的每种状态各一条用例，`sessionExpired` spy 只被调用一次
- [ ] 2.8 W3.2 正文 i18n 与可访问性：`page.account_authorizations.*` 三种语言；语言取自 `?lang=`；跟随 `prefers-color-scheme`；360 px 下无横向滚动；按钮 ≥ 44 px；验证：Playwright 在 `?lang=ja-JP` 下断言 `<html lang>` 与正文；360 px 视口下断言 `scrollWidth <= clientWidth`；axe 零 serious 和 critical
- [ ] 2.9 W3.3 移交记录：在 design 和 `prototypes/website/README.md` 中注明 `consent.html` 是 SDK UI Kit 同意页的参考稿，不属于官网路由；验证：Playwright 访问 `/consent` 渲染 404

## 3. 开发者后台（第 2–6 周，FE）

- [ ] 3.1 D3.1 `views/apps/detail/modules/oauth-client.vue`：sandbox / production 切换（`?env=`）；`client_id` 只读；表单包括认证方式、`jwks`、`redirect_uris[]`、四组 `allowed_domains`、`ip_allowlist[]`；校验规则来自 `rules.dev.oauth_client.update` 加本地正则；提交带 `expected_revision`；处理 3901 和 1001 字段回填；非企业版时 `private_key_jwt` 禁用，1304 auth_tier 显示配额提示；依赖：1.10，MVP3 后端 `dev.oauth_client.get/update`（后端 change 待建）；验证：vitest 覆盖裸 `*`、CIDR、jwks 缺 kid、https 校验；Playwright 覆盖环境切换后的请求参数和 3901「查看最新」
- [ ] 3.2 D3.1 `modules/secret-card.vue`（AppSecret 与 client_secret 共用）：只显示掩码和轮换时间；轮换按钮用 `GatedButton`，无权限时禁用不隐藏；确认后调用 `dev.apps.secret.rotate` 或 `dev.oauth_client.secret.rotate?env=`；1104 step-up 后用同一 `request_id` 重发；结果在 SecretRevealModal 中展示；依赖：MVP3 后端 `dev.apps.secret.rotate`、`dev.oauth_client.secret.rotate`（后端 change 待建）；验证：Playwright 断言弹窗按 Esc 不能关闭、勾选「我已保存」后可关闭；轮换 sandbox 后 production 的掩码不变（AC-OAC-03）；step-up 重发的 `request_id` 与首次相同
- [ ] 3.3 D3.1 `modules/scope-request.vue`：已批准 scope 和能力的标签；申请对话框（`capabilities[]`、`scopes[]`、`purpose`）以 `dev.apps.capabilities.request` 门控，无权限时隐藏；成功提示「随下一次审核由租户确认」；按 1.1 的裁决挂到对应页签；依赖：1.1，MVP3 后端 `dev.apps.capabilities.request`（后端 change 待建）；验证：Playwright 中 Viewer 看不到申请按钮，Editor 提交后请求体字段正确
- [ ] 3.4 D3.2 `modules/webhook-config.vue`：`webhook_url`（https）；事件多选取 1.8 生成的枚举；随 `dev.oauth_client.update` 保存；「测试」调用 `dev.oauth_client.webhook.test`，展示 HTTP 状态、耗时和签名头示例；显示 `webhook_state=disabled` 横幅；依赖：1.8，MVP3 后端 `dev.oauth_client.webhook.test`（后端 change 待建）；验证：vitest 校验 http 地址时不发请求；Playwright 测试成功和失败两种结果卡片
- [ ] 3.5 D3.2 `modules/webhook-deliveries.vue`：`dev.webhooks.deliveries.list` 分页和状态筛选；列为 event_id、事件、状态（`labels.webhook_delivery_state.*`）、尝试次数、最近响应、下一次重试；只有 `failed` 行有「重投」（`dev.webhooks.deliveries.redeliver`）；状态覆盖 no-results 和 1005；依赖：MVP3 后端 `dev.webhooks.deliveries.*`（后端 change 待建）；验证：Playwright 重投后 event_id 不变（AC-OAC-06），delivered 行没有重投按钮
- [ ] 3.6 D3.3 `modules/app-authorizations.vue`：`dev.authorizations.stats` 的统计卡和 scope 分布；按 openid 查询 `dev.authorizations.list?openid=`；只读，没有撤销入口；依赖：MVP3 后端 `dev.authorizations.*`（后端 change 待建）；验证：Playwright 查询结果只含本小程序的记录（AC-EUA-09），空结果显示 no-results
- [ ] 3.7 D3.4 `modules/app-files.vue`：`dev.files.list` 分页展示元数据，按类型筛选；删除用 `GatedButton`（禁用不隐藏），需确认，成功后移除该行；1002 时刷新；依赖：MVP3 后端 `dev.files.list/delete`（后端 change 待建）；验证：Playwright 删除后总数减一（AC-CAP-06）；vitest 断言无权限时按钮禁用且有 `gateReason`
- [ ] 3.8 D3.5 文档中心：侧栏 `docs` 用 iframe-page 加载 `VITE_MP_DOCS_URL`，并提供「在新窗口打开」链接；三个环境的 `.env*` 填入 1.3 确定的地址；验证：Playwright 点击菜单后 iframe 的 `src` 等于构建变量
- [ ] 3.9 `apps_detail` 页签组合与读门控：按 1.1 的裁决组合 credentials 和 webhooks 页签；四个页签按读方法门控，隐藏时直达返回 403；离线时禁用全部写按钮；验证：Playwright 中 Editor 访问 `?tab=credentials` 渲染 403，且没有 `dev.oauth_client.get` 请求
- [ ] 3.10 开发者页面正文 i18n：`page.oauth_client.*`、`page.webhooks.*`、`page.app_authorizations.*`、`page.app_files.*`、`labels.webhook_delivery_state.*`、`labels.auth_tier.*` 三种语言；验证：契约测试三种语言 key 集合相等；ESLint 中文字面量规则对新模块零告警

## 4. 租户管理后台（第 2–6 周，FE）

- [ ] 4.1 T3.1 `views/apps/detail/modules/capabilities.vue`（`?tab=caps`）：数据取自 `tenant.apps.get` 的 `capability_requests[]`；页签按 `tenant.apps.capabilities.decide` 门控；裁决对话框按 1.4 的裁决支持部分批准，驳回时填写原因；成功后刷新；处理 3901；依赖：1.4，MVP3 后端 `tenant.apps.capabilities.decide`、`tenant.apps.get`（后端 change 待建）；验证：Playwright 批准 `phone` 后它移入已批准列表；Reviewer 直达返回 403；开发者侧发布门禁 `capabilities_approved` 通过（AC-APP-06，跨应用 E2E）
- [ ] 4.2 T3.1 审核工作台提示：`reviews_detail` 在版本含待裁决能力申请时，对 Reviewer 只显示文字提示（不跳转），对 Owner 和 Admin 显示跳往 `apps_detail?tab=caps` 的链接；依赖：1.4；验证：Playwright 用 Reviewer 和 Admin 两个角色对比
- [ ] 4.3 T3.2 `views/settings/modules/auth-policy.vue`（design D5）：读用 `tenant.auth_policy.get`，写用 `update` 并带 `expected_revision`；禁用 scope 的可选项取 `disableable_scopes[]`；新增禁用项时先确认撤销影响（AC-EUA-05 / 3412 文案）；可编辑强制 MFA 角色和 `user_source_default`；处理 1104 step-up、3901、1001；依赖：1.6、1.9（T-31），MVP3 后端 `tenant.auth_policy.*`（后端 change 待建）；验证：vitest 断言 `tenant.settings.update` 请求体不含授权策略字段；Playwright 中取消确认时不发请求，3901 时保留勾选
- [ ] 4.4 T3.3 `views/users/index.vue`：`tenant.users.list` 分页与筛选；状态用 `labels.end_user_state.*`；封禁用 `GatedButton`，弹出确认框，载荷按 1.5；解封无权限时隐藏；按 1.5 脱敏展示 PII；依赖：1.5，MVP3 后端 `tenant.users.list/ban/unban`（后端 change 待建）；验证：Playwright 封禁后行状态变化；Auditor 菜单中没有该页，直达返回 403；vitest 断言列表中没有明文手机号
- [ ] 4.5 T3.3 `views/users/detail/[usr].vue`：`tenant.users.get` 显示资料和状态，`tenant.users.authorizations.list` 显示授权记录；撤销授权用 `GatedButton`，需确认，成功后移除；提供封禁入口；1002 渲染 404；依赖：MVP3 后端 `tenant.users.get`、`tenant.users.authorizations.*`（后端 change 待建）；验证：Playwright 撤销后列表少一项（AC-EUA-04 的租户侧）；不存在的用户渲染 404
- [ ] 4.6 租户页面正文 i18n：`page.capabilities.*`、`page.auth_policy.*`、`page.end_users.*`、`labels.end_user_state.*` 三种语言；确认这些 key 位于租户可覆盖的命名空间（`page.*` / `labels.*`）内；验证：契约测试三种语言 key 集合相等；租户覆盖 `page.end_users.title` 后页面显示覆盖文案

## 5. 平台管理后台（第 2–6 周，FE）

- [ ] 5.1 O3.1 `views/oauth/scopes/index.vue`：`admin.scopes.list` 列表，列包括标题和说明（当前语言，回退 zh-CN）、`min_auth_tier`、同意、每次确认、租户可禁用、弃用；布尔列和状态列用文字标签；依赖：1.9（O-C22），MVP3 后端 `admin.scopes.list`（后端 change 待建）；验证：Playwright 中已弃用行显示文字标签；无权角色直达返回 403 且没有请求
- [ ] 5.2 O3.1 新增、编辑、弃用：表单含三语标题和说明及四个属性；编辑时 scope 名只读，带 `expected_revision`（N3-04）；没有删除按钮；弃用需确认，并写明不可恢复（O-G30）；写操作走 step-up；依赖：1.7、1.8，MVP3 后端 `admin.scopes.create/update/deprecate`（后端 change 待建）；验证：Playwright 新增时缺 ja-JP 标题，1001 回填到对应字段；弃用后行状态变化；页面中没有删除按钮
- [ ] 5.3 O3.2 `views/oauth/keys/index.vue`：`admin.signing_keys.list` 列表，列为 kid、`alg`（取自数据）、归属、状态（`labels.signing_key_state.*`）、创建、激活、退役时间，可按归属和状态筛选；依赖：MVP3 后端 `admin.signing_keys.list`（后端 change 待建）；验证：Playwright 按租户筛选后只剩该租户的密钥；vitest 断言源码中没有 `'RS256'` 字面量
- [ ] 5.4 O3.2 轮换：紧急轮换用 `GatedButton`（禁用不隐藏），弹出 ConfirmReasonDialog 填写原因，并说明 id_token 立即失效；1104 走 step-up；3902 时显示待第二审批的结果，并把 `approval_id` 推入 `useApprovalStore`（design D6）；按 1.7 的 O-G18 裁决提供常规轮换（`emergency=false`）入口和说明；依赖：1.7、1.9（O-C04），MVP3 后端 `admin.signing_keys.rotate`（后端 change 待建）；验证：Playwright 中紧急轮换返回 3902 后顶栏徽标加一，列表不变；无原因时不能提交

- [ ] 5.5 运营页面正文 i18n：`page.oauth_scopes.*`、`page.signing_keys.*`、`labels.signing_key_state.*` 三种语言；验证：契约测试三种语言 key 集合相等；ESLint 中文字面量规则零告警

## 6. 验收与闸口（第 6–8 周，FE + QA）

- [ ] 6.1 E2E 切换到 MVP3 后端测试实例和种子账号，覆盖每个面的 Owner 和最低角色，以及终端用户的 SDK token 注入；依赖：MVP3 后端 change（待建）的种子与菜单；验证：四个应用对真实实例完成登录或 H5 加载
- [ ] 6.2 主路径 E2E（plan §4 第 1 条）：W3.1、W3.2、D3.1–D3.5、T3.1–T3.3、O3.1–O3.2 每个页面任务至少一条主路径，外加该页涉及的 §11 状态（loading、empty、1003 可重试、403、3901、1005、offline）；验证：`web/e2e` 的 MVP3 套件全绿，报告归档
- [ ] 6.3 角色矩阵参数化 E2E（plan §4 第 2 条）：按 permissions.json 为 developer 的四个角色、tenant 的五个角色、operations 的六个角色计算 `buttons[]`，逐个验证新页面的菜单可见性、按钮隐藏或禁用、直达 URL 返回 403；验证：参数化用例全绿，矩阵与 permissions.json 由脚本生成，不手写
- [ ] 6.4 `check-route-methods`（plan §4 第 3 条）：本 change 涉及的 `dev.*`、`tenant.*`、`admin.*` 写方法都有页面入口；验证：CI 步骤通过，例外清单不新增条目
- [ ] 6.5 `check-menu-seed`：tenant 的 `users`、`users_detail` 和 operations 的 `oauth_scopes`、`oauth_keys` 的路由 key 与后端菜单种子一致；验证：CI 步骤通过
- [ ] 6.6 i18n 完整性（plan §4 第 4 条）：三种语言的 key 集合相等；新页面正文没有硬编码中文；文档站 en-US 和 ja-JP 导航齐全；验证：契约测试与 ESLint 全绿；三种语言下各截一张图归档
- [ ] 6.7 Owl 品牌检查（plan §4 第 5 条）：扫描四个应用和文档站的构建产物与页面标题，对外名称不出现 `MP` 产品名；验证：品牌扫描脚本通过，白名单只含技术标识
- [ ] 6.8 可访问性：对新路由和 H5 运行 `@axe-core/playwright`，零 serious 和 critical；H5 在 360 px 下测试；验证：a11y 报告归档
- [ ] 6.9 **MVP3-W 闸口评审**：汇总 6.1–6.8 的报告；第 1 阶段裁决全部为「已确认」，或在评审记录中列出遗留项和负责人；记录 O-G14 的去向；验证：评审记录提交到 `docs/` 并附全部报告链接
