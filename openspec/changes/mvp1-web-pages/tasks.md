# Tasks

周次按 MVP1 开工周计。泳道：FE-D（开发者后台）、FE-T（租户管理后台）、FE-O（平台管理后台）；契约裁决由契约负责人与 FE 共同完成。后端方法均由 MVP1 后端 change（待建）交付，下文写作「依赖：MVP1 后端 `<方法>`（后端 change 待建）」。

## 1. 契约裁决与 SDK 再生成（第 1–2 周，契约负责人 + FE）

- [ ] 1.1 **T-01（最高优先级）**：MVP1 种子套餐 `review_mode=tenant_only`、`platform_sample_ratio=0`；更新 schema §3 / 架构 D 默认值说明、`services/mp-review.md` §1 放宽规则说明、`frontend/consoles.md` §7.2（「已转平台复核」标为 MVP2）、`product/user-stories.md` AC-REV-01 / AC-REV-09 / AC-SET-01 的 MVP1 说明、计划 §5.1 标记已裁决；依赖：MVP1 后端种子数据（后端 change 待建）；验证：评审记录签字，种子文件中所有 MVP1 套餐 `review_mode=tenant_only`、比例为 0
- [ ] 1.2 T-02：3202 判定改为「审核员与开发者组织成员按已验证邮箱关联」或删除该规则；更新 state-machines §2、mp-review §5、consoles §7.2、AC-REV-06；验证：文档 diff 评审通过，`tenant.reviews.claim/decide` 的 permissions.json `conditions` 与裁决一致
- [ ] 1.3 T-03、T-04、T-05、T-06：驳回原因 10–500 字写进 `tenant.reviews.decide` 载荷；队列默认 `due_at ASC`；工作台以 checklist 快照为准、不切换模板；checklist 项类型 `bool/text/choice`；同步修改 consoles §7.2；验证：`gen-sdk.mjs` 生成的 `rules.tenant.reviews.decide` 含 `reason` 长度规则
- [ ] 1.4 T-07、T-08、T-50：补 `tenant.reviews.get` 响应结构（版本、scan_report、包结构、声明与已批准能力、`stage=tenant` 历史）、新增 `tenant.versions.download`、删除 `tenant.reviews.list` 的 `stage` 参数；更新 catalog、permissions.json、consoles §6.2 / §6.5；验证：catalog `tenant.reviews.get.response_schema` 不再是 `x-loose`，`check-route-methods` 能找到 `tenant.versions.download` 的页面入口
- [ ] 1.5 T-10、T-11：到期只标记 `expired`、不清空领取；新增「已被他人领取」专用错误码并加入 `error-codes.json` 与三语 `error.*` 词条；修正 schema §7、mp-review §5 / §7；验证：错误码词典与 `error.*` key 契约测试通过
- [ ] 1.6 T-12、T-13、T-14、T-15、T-16、T-49：以 catalog 为准修正 state-machines §6、authn-authz §1、架构 J；`tenant.host_apps.keys.create{environment}`；补 `host_app_admin` 维护方法；`tenant.host_apps.update` 改 revisioned；暂停原因可选；验证：catalog 与 permissions.json 的 `tenant.host_apps.*` 条件一致（T-15 冲突消除）
- [ ] 1.7 T-18：新增 `tenant.host_bindings.revoke` 并在 consoles §6.2 `host-bindings` / `host-apps_detail` 按钮码列登记；验证：catalog 与 permissions.json 均含该方法
- [ ] 1.8 T-20、T-55：`tenant.developer_orgs.approve{decision, reason?}` 写进 catalog 与 mp-developer §5；MVP1 只做租户手工审批，`auto_approve_orgs` 移出 `notify_channels`、自助入驻标为 MVP2；验证：catalog 载荷非 `x-loose`，计划 §5.1 标记已裁决
- [ ] 1.9 T-21、T-54：确定 `apps_detail` 版本 / 发布页签的读取来源（`tenant.apps.get` 内嵌或新方法）；恢复 `platform_offline` 返回 3103，修正 AC-LST-05；验证：catalog 与 user-stories diff 评审通过
- [ ] 1.10 T-29、T-48：首页待办数据源定为各列表 `total`；卡片按读方法门控；更新 consoles §7.5 MVP1 基础版说明；验证：评审记录
- [ ] 1.11 T-33、T-42：定义 settings general 字段并补进 `tenant.settings.update` 载荷；`tenant.members.add{email, role}` 邮箱邀请与有效期；验证：两个方法的 catalog 载荷非 `x-loose`
- [ ] 1.12 T-44、T-45、T-46、T-47、T-51：租户 `login` 增加 `mfa-enroll` 与 `invites-accept` 路由（更新 consoles §6.2 与菜单常量路由清单）；激活流程豁免 1303；TOTP 错码；`VITE_APP_TITLE=Owl`；共享域名登录选租户方案；验证：consoles §2 / §6.2 / §10 diff 评审通过，`.env*` 示例标题为 Owl
- [ ] 1.13 T-52：审核模板载荷（`name`、`checklist.items[]`、`is_default`、根部 `stage`）、默认模板不可删除；验证：`tenant.review_templates.create/update` 载荷非 `x-loose`
- [ ] 1.14 D-05 与 MVP1-C：上传初始状态统一为 `validating`，修正架构 G、H 节；`dev.versions.upload` 的 `request_schema` 改为 multipart 字段、`{version_ref, state}` 移到 `response_schema`；验证：catalog 中 `dev.versions.upload` 与 `upload_sessions.complete` 响应形状一致
- [ ] 1.15 D-04、O-C08：发布按钮按 consoles §5.2 隐藏并修正 AC-REL-10；高危动作一律双人审批，修正架构 E 矩阵；验证：user-stories 与架构 diff 评审通过
- [ ] 1.16 D-06、D-07、D-08：补 `dev.invites.list` / `dev.invites.revoke` 与 `dev.hosts.options`；D-07 按 mp-developer §5 定为 `tenant_ref` 取当前账号所属租户，在 consoles §6.1 与 catalog `dev.orgs.create` 说明中写明；验证：catalog 与 permissions.json 含新方法，consoles §6.1 / §6.5 登记
- [ ] 1.17 D-09、D-13、D-21、D-22：定义 `auth.password.reset` 载荷；`verify-email` 统一为 `login` 子模块；MFA 规则、字段长度与口令强度写进 authn-authz 与 catalog 载荷约束；验证：`rules.auth.register`、`rules.auth.password.reset` 生成成功
- [ ] 1.18 D-14、D-15、D-16、D-17、D-18、D-20：删除架构 I 节「补充材料」；灰度比例 1–100；`upload_sessions.*` 补进 authn-authz 最小权限；下载按 query 隐藏；`dev.versions.get` 返回 `submitted_by`；删除组织守卫改 3103 并修正 AC-ORG-08；验证：permissions.json 与 user-stories diff 评审通过
- [ ] 1.19 O-G04、O-G24、O-C09：补 `admin.apps.unsuspend`；`admin.host_apps.keys.revoke` 入口定为 MVP2 `tenants_detail` 并登记为 MVP1 例外；`admin.apps.restore` 收紧为 PlatformAdmin；验证：permissions.json 与 state-machines §3 一致
- [ ] 1.20 O-G08、O-G12：文档承认运营首次 TOTP 登记复用 f8 `mfa-enroll`；TOTP 错码与 T-46 共用；验证：consoles §6.3 与 error-codes 更新
- [ ] 1.21 O-C14、O-C22、O-C24、O-G19、O-G22：修正 user-stories 附录 A 的 permissions.json 结构、authn-authz §4 PlatformAdmin 范围、approvals 路由角色显式列表、种子角色只读、`admin.users.*` 载荷；验证：`admin.users.create` 载荷非 `x-loose`，consoles §6.3 角色列无「对应角色」字样
- [ ] 1.22 计划未列入 §5.1 的缺口 D-02、D-10、D-12：按 design D4 给出裁决并回写计划 §5.1（D-02 明确归 MVP3，删去 D1.5 的 D-02 引用）；验证：评审记录列出每项结论
- [ ] 1.23 MVP1-A 双人审批闭环（已裁决：MVP1 交付最小 `approvals` 页，design D4）：把裁决写进计划 §2 / §3.1 / §5.1，并确认 `admin.apps.suspend` 是否按 O-C08 补 `secondApprover`、更新 permissions.json；依赖：无；验证：计划与 permissions.json 已更新，评审记录签字
- [ ] 1.24 MVP1-B 能力门禁（已裁决，design D4）：MVP1 种子套餐与小程序登记预批准默认能力 / scope 集合；提审对超出已批准集合的声明返回 3004；发布弹窗对 `capabilities_approved` 只显示说明不跳转；更新 state-machines §4、consoles §7.3（跳转 credentials 标为 MVP3）、mp-review §4 提审守卫、计划 §5.1；依赖：MVP1 后端种子与提审守卫（后端 change 待建）；验证：种子中每个 MVP1 套餐有默认已批准能力集合，文档改动已合并
- [ ] 1.25 租户激活流程契约（T-44、T-45 细化，MVP2 申请 → 激活 E2E 依赖本项）：定义 Owner / 成员接受邀请的 token 载荷与路由 `/invites/accept`、首次 TOTP 登记后租户 `pending → active` 的触发方法、激活流程内 `auth.*` 与邀请接受豁免 1303 的方法清单；更新 mp-identity §7、mp-saas §7、AC-TNT-04 / AC-TNT-05、consoles §2（1303 弹窗登出码在激活流程内不触发）；依赖：MVP1 后端租户邀请接受与激活方法（后端 change 待建）；验证：评审记录签字，catalog 含邀请接受方法且载荷非 `x-loose`
- [ ] 1.26 重新生成 console-sdk：`gen-sdk.mjs` 产出 MVP1 方法类型、`perm-codes.ts`、`rules.<methodId>`、`error.*` key；依赖：f1 生成器；验证：`gen-sdk.mjs --check` 与 `pnpm -r typecheck` 通过
- [ ] 1.27 扩充 `web/e2e/mock-server`：按裁决后的载荷补全 MVP1 方法 fixture，含 3201 / 3202 / 3204 / 3300 / 3303 / 3901 / 3902 / 1304 / 1603 / 1104 step-up 样本；验证：对每个 MVP1 方法 `curl` 返回信封 `code=0`，错误样本可按请求头注入
- [ ] 1.28 **第 1 阶段检查（第 2 周末）**：§5.1 每个条目都有「已裁决」或「顺延 + 影响任务」记录；验证：评审记录附 catalog / permissions.json diff 与 SDK 再生成日志

## 2. 页面公共组件与 MVP1 路由清单（第 2–3 周，FE）

- [ ] 2.1 三个控制台的 `menu-keys.json` 与菜单种子 key 清单只含 MVP1 路由（design D5）；依赖：MVP1 后端菜单种子（后端 change 待建）；验证：`check-menu-seed` 通过
- [ ] 2.2 新增 `web/scripts/route-methods-deferred.json` 并让 `check-route-methods` 读取（登记 MVP2+ 方法与 1.19 的例外）；验证：删除任一 MVP1 页面按钮码的分支 CI 失败，MVP2 方法不报错
- [ ] 2.3 `packages/shared` 新增 `StatusTag`、`ConfirmReasonDialog`（原因 + 可选名称确认）、`CountdownCell`；验证：vitest 组件测试覆盖名称不匹配时确认按钮禁用、倒计时过期标红
- [ ] 2.4 `packages/shared` 新增 `ScanReport`（结构 / appId / 大小 / 静态扫描四组，`invalid` 违规置顶）；验证：vitest 以 dev / invalid 两份 fixture 快照通过
- [ ] 2.5 `packages/shared` 新增 `withStepUp`（1104 → TOTP 对话框 → 同 `request_id` 重放，design D7）；验证：vitest 断言重放请求的 `request_id` 不变、取消时不重放
- [ ] 2.6 `packages/shared/src/review/`：`ReviewSurfaceAdapter` 接口、`ReviewQueue`、`ReviewWorkbench`（`ReviewInfoPanel`、`ReviewDecisionPanel`）骨架（design D1）；验证：dependency-cruiser 断言 `packages/shared` 不 import 任何 `apps/*`，组件以假适配器渲染通过
- [ ] 2.7 `labels.*` 枚举词条（`version_state`、`review_state`、`listing`、`org_state`、`host_binding_state`、`host_key_state`、`miniapp_state`）三语首批；验证：三语 key 集合相等的契约测试通过

## 3. 开发者后台（第 2–8 周，FE-D）

- [ ] 3.1 D1.1 登录子模块业务字段：`views/_builtin/login/modules/{register,reset-pwd,verify-email}.vue` 接 `auth.register`、`auth.password.reset`、`auth.verify_email`，未验证邮箱只能停留验证页；依赖：任务 1.17；MVP1 后端 `auth.register`、`auth.password.reset`、`auth.verify_email`（后端 change 待建）；验证：Playwright 注册 → 验证 → 登录旅程、1201 字段回填用例通过
  - 2026-12-04 F8 已交付注册与邮箱验证子模块。真实 Chrome 使用本地模拟服务验证注册、1201 字段回填、未验证登录被拒、邮件链接兑换及验证后登录。真实邮件签发、未验证账号限制及找回口令继续由本任务跟踪。 [F8 验收](../../../docs/handoff/TASK-SNAPSHOT-2026-12-04-f8-developer-registration.md)
- [ ] 3.2 D1.2 `views/invites-accept/index.vue`：未登录跳 `login?redirect=`，`dev.invites.accept` 成功后刷新 `orgs[]`，1002 / 1304 结果页；依赖：MVP1 后端 `dev.invites.accept`（后端 change 待建）；验证：Playwright 覆盖未登录跳转、过期、席位满三种情形
- [ ] 3.3 D1.3 `views/home/index.vue`：我的组织、最近版本、待办（invalid / rejected / gray），`orgs[]` 为空时空状态跳 `orgs` 创建表单（D-12 裁决）；依赖：任务 1.22；MVP1 后端 `dev.orgs.list`、`dev.apps.list`（后端 change 待建）；验证：Playwright 空组织与有待办两种状态通过
- [ ] 3.4 D1.4 `views/orgs/index.vue` 与 `views/orgs/detail/[org].vue`（资料、成员、邀请页签）：创建组织（pending 提示）、资料 3901、邀请（admin 仅 Owner）、改角色、移除（禁用不隐藏）、转让（Owner + step-up）、删除（Owner，3103 守卫）、邀请列表与撤销；依赖：任务 1.16、1.18；MVP1 后端 `dev.orgs.*`、`dev.members.*`、`dev.invites.list/revoke`（后端 change 待建）；验证：Playwright 以 Owner / Admin / Editor 参数化断言按钮隐藏或禁用、成员页签对 Editor 403
- [ ] 3.5 D1.5 `views/apps/index.vue`、`views/apps/create/index.vue`、`views/apps/detail/[app].vue` + `modules/overview.vue`：按当前组织列表与筛选、登记后 SecretRevealModal、3002 / 1001 回填、pending 组织 1103 提示、编辑带 revision、删除仅 Owner；依赖：MVP1 后端 `dev.apps.*`（后端 change 待建）；验证：Playwright 登记旅程断言弹窗不可 Esc 关闭、Viewer 直达 `/apps/create` 为 403
- [ ] 3.6 D1.6 `views/versions/upload/[app].vue` + `modules/upload-form.vue`：JSZip 预检、≤ 20 MB 单请求 / > 20 MB 分片、Worker 计算 sha256、续传横幅与 abort、3100 / 3101 / 3102 / 3105 / 1304 / 1603 呈现；依赖：任务 1.14、2.4；MVP1 后端 `dev.versions.upload`、`dev.versions.upload_sessions.*`（后端 change 待建）；验证：vitest 预检 6 种样例包；Playwright 8 MB 单请求与 28 MB 分片（刷新后续传）旅程通过
- [ ] 3.7 D1.7 `modules/versions.vue`（apps_detail 版本页签）与 `views/versions/detail/[ver].vue`：validating 轮询（2 s × 60）、校验报告、提审（revision、3103、3004）、撤回、下载；依赖：任务 1.18、2.4；MVP1 后端 `dev.versions.list/get/submit_review/withdraw/download`（后端 change 待建）；验证：Playwright 上传 → 校验通过 → 提审 → 撤回 → 再提审旅程通过，Viewer 无提审 / 撤回 / 下载按钮
- [ ] 3.8 D1.8 `modules/reviews.vue`：`dev.reviews.get` 时间线（stage、decision、reason、decided_at，不显示审核员）、驳回原因突出；依赖：任务 1.18（D-14）；MVP1 后端 `dev.reviews.get`（后端 change 待建）；验证：组件测试断言 DOM 中无审核员标识；Playwright 驳回后查看原因用例通过
- [ ] 3.9 D1.9 `modules/release-panel.vue`：概要条、发布弹窗（只列 approved、1–100 比例、3300 门禁：`host_binding` 跳转宿主绑定页签，`capabilities_approved` 按 MVP1-B 裁决只显示说明）、调整比例（3303）、回滚（名称确认）、下架 / 上架（原因必填、tenant_offline / platform_offline 禁用）、release_event 时间线；依赖：任务 1.15（D-04）、1.18（D-15）、1.24（MVP1-B）；六条发布后端接口已验收，契约 `75672254`；验证：Playwright 覆盖 3300 门禁跳转、ratio 10 → 100 全量、回滚铸造新 version_code 显示。 [接口与验收交接](../../../docs/gates/evidence/mvp1-release-lifecycle-20261205/README.md)
- [ ] 3.10 D1.10 `modules/host-bindings.vue`：列表与状态、宿主选择（D-08 新方法）、rejected / revoked 可重新申请；依赖：任务 1.16；MVP1 后端 `dev.apps.host_bindings.list/request`、宿主查询方法（后端 change 待建）；验证：Playwright 申请 → 状态 requested；Editor 直达 `?tab=host-bindings` 为 403 且无请求
- [ ] 3.11 D1.11 `views/account/index.vue`（资料只读、改口令、MFA 启用 / 关闭、恢复码一次性展示、本地语言切换）与 `403/404/500` 文案；依赖：任务 1.17（D-21）、1.22（D-10）；MVP1 后端 `auth.password.change`、`auth.mfa.*`（后端 change 待建）；验证：Playwright 启用 TOTP 旅程通过；404 页对他组织资源不泄露存在性
- [ ] 3.12 开发者后台正文词条：以上页面全部 `page.developer.*` 正文、表单标签、提示的 zh-CN / en-US / ja-JP；验证：三语 key 集合相等，ESLint 硬编码中文检查对 `apps/developer/src/views` 零告警

## 4. 租户管理后台（第 2–8 周，FE-T）

- [ ] 4.1 T1.1 登录：在 f8 品牌注入上补默认品牌 Owl 标题与 Logo、共享域名选租户（T-51 裁决）；依赖：任务 1.12；MVP1 后端 `auth.login`、`auth.mfa.*`、`public.tenant_branding.get`（后端 change 待建）；验证：Playwright 自定义品牌、默认品牌（标题为 Owl）、共享域名选租户三种情形通过（激活与首次 TOTP 登记见 4.2）
- [ ] 4.2 T1.1 租户激活流程（MVP2 租户申请 → 激活 E2E 依赖本任务）：常量路由 `views/invites-accept/index.vue`（接受邀请、设置口令）→ 登录页 `mfa-enroll` 首次 TOTP 登记 → 租户 `active` 后进入首页；激活流程内收到 1303 不弹窗登出，激活完成后才按底座规则处理 1303；依赖：任务 1.12、1.25；MVP1 后端租户邀请接受与激活方法、`auth.mfa.enroll/verify`（后端 change 待建）；验证：Playwright 以 pending 租户的 Owner 邀请链接走完「接受邀请 → 设置口令 → 登记 TOTP → 首页」旅程，成员调用其他租户接口仍返回 1303
- [ ] 4.3 T1.2 `views/home/index.vue` 基础版：三张待办卡片、按读方法门控、点击跳转；依赖：任务 1.10；MVP1 后端 `tenant.reviews.list`、`tenant.host_bindings.list`、`tenant.developer_orgs.list`（后端 change 待建）；验证：Playwright 按 5 个租户角色参数化断言卡片可见集合
- [ ] 4.4 T1.3 `views/host-apps/index.vue`：列表（HostAdmin 只见本人宿主）、登记 / 编辑（revision）/ 暂停 / 恢复仅 Admin+、1304 配额；依赖：任务 1.6；MVP1 后端 `tenant.host_apps.list/create/update/suspend/unsuspend`（后端 change 待建）；验证：Playwright HostAdmin 只见一行且无登记按钮、1304 状态通过
- [ ] 4.5 T1.3 `views/host-apps/detail/[host].vue` 资料与 Host Key 页签：签发 / 轮换 / 吊销均经 `withStepUp`，SecretRevealModal，rotating 7 天倒计时，吊销输入完整 host_key 确认；HostAdmin 访问他人宿主 403；依赖：任务 1.6、2.5；MVP1 后端 `tenant.host_apps.get`、`tenant.host_apps.keys.*`（后端 change 待建）；验证：Playwright 签发（含 1104 step-up）→ 轮换 → 吊销旅程通过，列表中无 secret 文本
- [ ] 4.6 T1.4 `views/host-bindings/index.vue` 与 `host-apps_detail?tab=bindings`：按状态 / 宿主筛选、批准、驳回原因对话框、已批准绑定撤销（T-18）；依赖：任务 1.7；MVP1 后端 `tenant.host_bindings.list/decide/revoke`（后端 change 待建）；验证：Playwright 批准后开发者发布门禁 `host_binding` 通过（跨应用 E2E 片段）
- [ ] 4.7 T1.5 `views/developer-orgs/index.vue`：状态筛选、批准 / 驳回（T-20 载荷）、1304、封禁（禁用不隐藏）/ 解封；依赖：任务 1.8；MVP1 后端 `tenant.developer_orgs.list/approve/suspend/unsuspend`（后端 change 待建）；验证：Playwright 开发者建组织 → 租户批准 → 开发者可登记小程序旅程通过
- [ ] 4.8 T1.6 审核队列 `views/reviews/index.vue`：注入 `tenant.reviews.*` 适配，列、筛选、「只看我领取的」、due_at 倒计时与过期标记、领取 / 释放（Reviewer 对他人领取禁用并说明）、默认排序（T-04）；依赖：任务 1.3、1.5、2.6；MVP1 后端 `tenant.reviews.list/claim/release`（后端 change 待建）；验证：Playwright 领取、释放、他人已领取、过期四种行状态通过
- [ ] 4.9 T1.6 工作台左栏 `views/reviews/detail/[id].vue`：版本信息、ScanReport、包结构树、能力差异高亮、历史审核（仅 stage=tenant）、包下载（T-08）；依赖：任务 1.4、2.4、2.6；MVP1 后端 `tenant.reviews.get`、`tenant.versions.download`（后端 change 待建）；验证：组件测试以裁决后的响应 fixture 渲染全部区块；1002 显示 404
- [ ] 4.10 T1.6 工作台右栏：领取状态门控（未领取 / 他人领取 / 3204）、checklist 按类型渲染（T-05、T-06）、required 校验、approve / reject 与原因规则（T-03）、`expected_revision`；依赖：任务 1.3、2.6；MVP1 后端 `tenant.reviews.claim/decide`（后端 change 待建）；验证：vitest 覆盖必填未填、驳回无原因、1001 `checklist.<key>` 回填
- [ ] 4.11 T1.6 裁决结果处理：成功只读、队列失效、3201 刷新只读、3901 保留输入与查看最新、withdrawn / 3103 只读、3202 与 T-11 新错误码文案；MVP1 不渲染平台复核与抽审分支（T-01）；依赖：任务 1.1、1.2、1.5；验证：Playwright 对 mock 注入 3201 / 3901 / 3204 / 3202 各一条用例通过，页面无「已转平台复核」文本
- [ ] 4.12 T1.7 `views/review-templates/index.vue`：列表与 checklist 编辑（NDynamicInput，类型 bool / text / choice，label_i18n 三语）、默认标记与设为默认、删除确认（默认模板不可删）；依赖：任务 1.13；MVP1 后端 `tenant.review_templates.*`（后端 change 待建）；验证：Playwright 新建模板 → 新提审的审核单使用该模板 checklist
- [ ] 4.13 T1.8 `views/apps/index.vue` 与 `views/apps/detail/[app].vue`（概览、版本、发布页签按 T-21 裁决）：强制下架 / 封禁原因必填（禁用不隐藏）、恢复仅 tenant_offline、platform_offline 禁用说明、解封；依赖：任务 1.9；MVP1 后端 `tenant.apps.list/get/force_offline/restore/suspend/unsuspend`（后端 change 待建）；验证：Playwright 强制下架后开发者发布页签「重新上架」禁用并显示原因
- [ ] 4.14 T1.9 `views/members/index.vue`：成员列表、邮箱邀请（T-42）、改角色（step-up）、移除；tenant_admin 相关仅 Owner、Owner 行不可移除；依赖：任务 1.11、2.5；MVP1 后端 `tenant.members.*`（后端 change 待建）；验证：Playwright 以 Owner / Admin 参数化断言 tenant_admin 选项禁用与 Owner 行移除禁用
- [ ] 4.15 T1.10 `views/settings/index.vue`（general、review-mode 页签）：general 按 T-33 字段保存（revision、3901、step-up）；review-mode 只读显示 `tenant_only`；依赖：任务 1.1、1.11；MVP1 后端 `tenant.settings.get/update`（后端 change 待建）；验证：Playwright 断言 review-mode 页签无单选与保存按钮，general 3901 用例通过
- [ ] 4.16 租户后台正文词条：以上页面全部 `page.tenant.*` 正文与提示的 zh-CN / en-US / ja-JP；checklist 标签按语言取 `label_i18n`；验证：三语 key 集合相等，ESLint 硬编码中文检查对 `apps/tenant/src/views` 零告警

## 5. 平台管理后台（第 3–8 周，FE-O）

- [ ] 5.1 O1.1 登录：确认 `pwd-login` / `totp` / `mfa-enroll` 在运营面可用，TOTP 错码文案（O-G12 裁决）；依赖：任务 1.20；MVP1 后端 `auth.login`、`auth.mfa.*`（后端 change 待建）；验证：Playwright 新运营账号首次登录登记 TOTP 旅程通过
- [ ] 5.2 O1.2 `views/home/index.vue`：只渲染当前角色可读且路由已在菜单中的卡片；依赖：任务 2.1；MVP1 后端 `admin.apps.list`（后端 change 待建）；验证：Playwright 按 6 个平台角色参数化断言卡片集合与无 1103 请求
- [ ] 5.3 O1.3 `views/apps/index.vue`：跨租户列表与租户切换过滤、`admin.apps.get` 详情抽屉、强制下架（原因 + 名称确认 + step-up → 3902 结果）、封禁（禁用不隐藏）、恢复（仅 platform_offline）、解封（O-G24）；依赖：任务 1.19、1.23（MVP1-A）、2.5；MVP1 后端 `admin.apps.*`（后端 change 待建）；验证：Playwright 强制下架返回 3902 后列表状态不变、Reviewer 按钮禁用
- [ ] 5.4 O1.4 `views/users/index.vue`：运营账号列表、新建 / 编辑（G-22 载荷）、停用 / 启用 / 重置口令确认；依赖：任务 1.21；MVP1 后端 `admin.users.*`（后端 change 待建）；验证：Playwright 新建账号 → 停用 → 启用旅程通过
- [ ] 5.5 O1.4 `views/access/roles/index.vue`、`views/access/menus/index.vue`、`views/access/policies/index.vue`：角色 CRUD 与分配（NTransfer）、三面菜单树编辑与 `sync_policies`、策略列表与新建 / 删除（种子只读）；依赖：任务 1.21；MVP1 后端 `admin.roles.*`、`admin.menus.*`、`admin.policies.*`（后端 change 待建）；验证：Playwright 修改菜单 → 同步策略 → 另一面账号重新登录后菜单变化
- [ ] 5.7 MVP1-A 最小审批页 `views/approvals/index.vue`：`admin.approvals.list` 列出待审批（动作、目标、发起人、原因、到期），本人发起的行按钮禁用（`requested_by = me`），批准（step-up）调 `admin.approvals.approve`、驳回调 `admin.approvals.reject`（原因必填）；菜单 key `approvals` 写入 MVP1 路由清单；依赖：任务 1.23、2.5；MVP1 后端 `admin.approvals.*`（后端 change 待建）；验证：Playwright 双账号用例：A 强制下架得 3902 → A 的行禁用 → B 批准 → 小程序变 `platform_offline`；驳回缺原因被拦截
- [ ] 5.6 运营后台正文词条：以上页面全部 `page.ops.*` 的 zh-CN / en-US / ja-JP；验证：三语 key 集合相等，ESLint 硬编码中文检查对 `apps/operations/src/views` 零告警

## 6. 验收与闸口 MVP1-W（第 9–10 周，FE 全员）

- [ ] 6.1 E2E 主链路（真实 MVP1 后端测试实例）：开发者注册 → 建组织 → 租户批准入驻 → 登记小程序 → 上传（单请求与分片各一）→ 提审 → 租户领取 → 通过 → 开发者申请宿主绑定 → 租户批准绑定 → 发布 ratio 10 → 全量；断言租户通过后版本为 `approved`（T-01）；依赖：MVP1 后端全部方法与种子（后端 change 待建）；验证：`web/e2e/mvp1/main-path.spec.ts` 全绿
- [ ] 6.2 E2E 驳回与撤回支线：租户驳回（原因）→ 开发者看到原因 → 新版本提审 → 开发者撤回 → 工作台只读；验证：Playwright 全绿
- [ ] 6.3 §11 状态覆盖：每个 MVP1 页面至少覆盖 loading、empty、error 可重试、403、3901、1005、offline（计划 §4 第 1 条）；验证：状态矩阵报告列出页面 × 状态全部通过
- [ ] 6.4 角色矩阵参数化 E2E：从 permissions.json 计算每个角色的 `buttons[]`，对 MVP1 全部路由断言菜单可见性、按钮隐藏或禁用、直接访问 URL 的 403；验证：开发者 4 角色、租户 5 角色、运营 6 角色矩阵报告全绿
- [ ] 6.5 CI 一致性：`check-route-methods`（含 deferred 清单）、`check-menu-seed`、`gen-sdk.mjs --check`、`mp/no-literal-perm-code` 全部通过；验证：主干 CI 截图归档
- [ ] 6.6 i18n 与品牌：三语 key 完整性；全部 MVP1 页面在 en-US / ja-JP 下无残留中文；对外名称为 Owl、构建产物与页面不含 `MP` 品牌字样（W-15）；验证：key 契约测试与产物字符串扫描报告归档
- [ ] 6.7 a11y：`@axe-core/playwright` 对 MVP1 全部路由零 serious / critical；验证：a11y 报告归档
- [ ] 6.8 **MVP1-W 闸口评审**：上架主链路前端闭环（开发者上传 → 提审 → 租户审核 → 租户批准绑定 → 发布）；评审记录附 6.1–6.7 报告、第 1 阶段裁决记录与遗留项（含 MVP1-A / MVP1-B 结论）；验证：评审记录已提交

## Workflow follow-up

- MVP1 后端 change 创建后，把本文「后端 change 待建」替换为具体 change 名与任务号。
- 闸口通过后归档本 change，并把三个能力的 specs 同步到主规格。
