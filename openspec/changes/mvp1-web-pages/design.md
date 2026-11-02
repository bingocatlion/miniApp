# Design

## Context

动机见 proposal.md。权威输入：
- 页面计划 `docs/product/frontend-dev-plan.md` §3.1（D1.1–D1.11、T1.1–T1.10、O1.1–O1.4）、§4（验收）、§5.1（缺口）；§1.1 的用户决定：MVP1 单级审核由租户承担。
- 前端设计 `docs/detailed-design/frontend/consoles.md` §5（hide / disable 规则）、§6.1–§6.3（路由树）、§6.5（读方法映射）、§7.1–§7.3（上传、审核、发布）、§8–§12（状态、i18n、品牌、状态组件、a11y）。
- 原型 `docs/product/prototypes/{developer,tenant,operations}/`（交互参考，「原型控制」条、状态面板和黄色待确认框实现时删除）。
- 契约 `docs/contracts/catalog.json`、`error-codes.json`、`docs/product/permissions.json`；验收条目 `docs/detailed-design/product/user-stories.md`（AC-REV、AC-VER、AC-REL、AC-HOST、AC-ORG、AC-APP、AC-LST、AC-SET）。

现状与约束：
- f8 已交付 `@mp/console-sdk`、`createMpApi()/flat()`、`useList` / `useMutation`、`hasAuth` / `gateReason` / `GatedButton`、`AsyncBoundary` 等 §11 状态组件、`SecretRevealModal`、三语词条框架、租户品牌注入、运营租户切换器、Playwright 与 `web/e2e/mock-server`。本 change 只新增页面与页面级公共组件，不改底座行为。
- 应用目录沿用 f8 与 consoles §1 的 `web/apps/{developer,tenant,operations}`（计划 §1 表格写作 `apps/ops`，以 consoles 为准）。
- catalog 中 MVP1 方法大多仍是 `x-loose` 载荷（`tenant.reviews.*`、`tenant.host_*`、`dev.versions.get` 等），必须先在第 1 阶段补齐载荷，生成的 `rules.<methodId>` 与 TS 类型才可用。
- 后端 MVP1 方法由 MVP1 后端 change（待建）交付；本 change 前期对 mock 开发，联调与验收依赖后端测试实例。

## Goals / Non-Goals

**Goals:**
- 上架主链路在三个控制台上端到端可操作：开发者上传 → 提审 → 租户领取并裁决 → 租户批准宿主绑定 → 开发者发布，形成 MVP1-W 闸口的 E2E 证据。
- 租户审核队列与工作台做成 `packages/shared` 公共组件，MVP2 运营复核只增加 `stage=platform` 适配与抽审标签，不复制页面。
- 每个页面的角色可见性、hide / disable、§11 状态与三语正文一次做全，不留到 MVP4 加固。

**Non-Goals:**
- 计划 §2 中 MVP2+ 的页面与页签：开发者 `apps_detail` 的 credentials / webhooks / authorizations / files / analytics / i18n 页签、组织用量页签、工作台配额卡、`search`、`docs`；租户 `developer-orgs_detail`、`users*`、`featured`、`search`、`analytics`、`audit`、`usage`，`settings` 除 general / review-mode 外的页签，`apps_detail` 的能力裁决；运营的平台复核、`approvals`、`tenants*` 及其余运维页。
- 后端方法、菜单种子的后端实现、catalog 生成器本身。
- 平台复核与抽审分支的前端展示（MVP2）。

## Decisions

### D1. 审核队列与工作台放进 `packages/shared/src/review/`
组件 `ReviewQueue`、`ReviewWorkbench`（左栏 `ReviewInfoPanel`、右栏 `ReviewDecisionPanel`）与复用的 `ScanReport`（开发者 §7.1 校验报告同一组件）。组件不直接调用 SDK，而是接收一个 `ReviewSurfaceAdapter`：`{ list, get, claim, release, decide, listTemplates, getTemplate, permCodes, stage }`。租户应用在 `apps/tenant/src/views/reviews/` 注入 `tenant.reviews.*` 适配；MVP2 运营应用注入 `admin.reviews.*` 并打开抽审标签。
- 备选：两个应用各写一份页面。否决：consoles §7.2 明确「ops 同构」，两份实现会在 3201 / 3204 / 3901 处理上漂移。
- 备选：把页面放进一个应用再被另一个引用。否决：consoles §1 禁止应用互相 import。
- `packages/shared` 只依赖 `packages/locales` 与适配接口类型，不依赖任何应用，保持单向依赖。

### D2. MVP1 审核模式固定为 `tenant_only`（T-01，已决定）
依据 2026-11-02 用户决定（计划 §1.1）与本 change 的范围：MVP1 种子套餐 `review_mode = tenant_only`、`platform_sample_ratio = 0`；租户 `settings?tab=review-mode` 只读展示，不渲染修改控件；工作台与队列不渲染「已转平台复核」「抽审」标签。实现上 `ReviewSurfaceAdapter.stage='tenant'` 且 `showSampling=false`，平台分支代码在 MVP2 change 中加入，而不是在 MVP1 写好再用开关隐藏。
- 文档修正（任务 1.1）：schema §3 / 架构 D 的套餐默认值、mp-review §1 的放宽规则说明（套餐本身为 `tenant_only` 即合法，与 AC-SET-01 不冲突）、consoles §7.2「已转平台复核」标注为 MVP2、AC-REV-01 / AC-REV-09 补 MVP1 模式说明。
- 风险：若 MVP1 后端种子仍为 `tenant_then_platform`，抽审命中的版本会滞留在 `platform_review`。由任务 1.1 的验证（种子套餐值）与 6.x 的 E2E 断言（通过后版本为 `approved`）兜底。

### D3. §5.1 其余缺口的建议裁决（全部 **待确认**，第 1 阶段逐项关闭）
specs 只写了文档已定的行为；下列条目的裁决结果在第 1 阶段写进文档后，页面按裁决实现，必要时以本 change 的 specs 增补场景。

| 缺口 | 建议裁决 | 影响页面 |
|---|---|---|
| T-02 | 3202 改按「审核员是否同时是该开发者组织成员」判定（按已验证邮箱关联）；若无法关联则删除该规则。前端不预先禁用「领取」，只处理服务端 3202 | T1.6 |
| T-03 | 驳回原因以 mp-review 为准：≥ 10 字、≤ 500 字，写进 catalog 载荷生成 `rules.tenant.reviews.decide` | T1.6 |
| T-04 | 队列默认排序 `due_at ASC`（mp-review §8），保留 `created_at DESC` 切换 | T1.6 |
| T-05 | 工作台以审核单的 checklist 快照为准，不提供模板切换；模板页只影响此后的新提审 | T1.6、T1.7 |
| T-06 | checklist 项类型 `bool / text / choice`，consoles §7.2 改为按类型渲染 | T1.6、T1.7 |
| T-07 | 补 `tenant.reviews.get` 响应：`{review, version{…, scan_report, package_tree, declared_*}, app{approved_capabilities, approved_scopes}, history[]}`；`history[]` 只含 `stage=tenant` | T1.6 |
| T-08 | 补 `tenant.versions.download`（TenantReviewers，302 签名 URL ≤ 10 分钟）；裁决前工作台提供下载 | T1.6 |
| T-50 | 租户面只看 `stage=tenant`；删除 `tenant.reviews.list` 的 `stage` 参数 | T1.6 |
| T-10 | 到期只标记 `expired`，不清空领取、不要求重新领取（与 AC-REV-13、state-machines §2 一致），修正 schema §7 / mp-review §7 | T1.6 |
| T-11 | 新增专用错误码「审核单已被他人领取」（建议 3205 ReviewClaimedByOther），不再复用 1103 | T1.6 |
| T-12、T-13、T-14、T-15、T-16、T-49 | 以 catalog 为准修正 state-machines §6 / authn-authz §1 / 架构 J；`keys.create` 载荷 `{environment}`；已有 active key 时签发返回 3103 提示改用轮换；补 `tenant.host_apps.admins.*` 维护 `host_app_admin`；`host_apps.update` 带 `expected_revision`（catalog 改 revisioned）；暂停原因可选 | T1.3、T1.9 |
| T-18 | 补 `tenant.host_bindings.revoke`（TenantHostPlus，原因必填，危险动作禁用不隐藏） | T1.3、T1.4 |
| T-20、T-55 | `tenant.developer_orgs.approve{decision: approve\|reject, reason?}` 写进 catalog，驳回即 `tombstoned`；MVP1 只有租户手工审批，`auto_approve_orgs` 与自助入驻留到 MVP2 | T1.5 |
| T-21、T-54 | `tenant.apps.get` 内嵌最近版本与发布摘要（或补 `tenant.versions.list` / `tenant.releases.list`）；恢复 `platform_offline` 按 state-machines 返回 3103，修正 AC-LST-05 | T1.8 |
| T-29、T-48 | MVP1 首页用三个列表的 `total`（`page_size=1`）拼待办数；卡片按读方法门控（等价于路由角色门控） | T1.2 |
| T-33、T-42 | general 页签字段：租户名称、联系人邮箱、默认语言（补进 `tenant.settings.update` 载荷）；`members.add{email, role}` 走邮箱邀请，邀请有效期 7 天，Owner 转让留到 MVP2 | T1.9、T1.10 |
| T-44、T-45、T-46、T-47、T-51 | 租户 `login` 增加 `mfa-enroll`（复用 f8 D6）与 `invites-accept` 常量路由；激活流程（接受邀请 → 设置口令 → TOTP 登记 → 租户 `active`）豁免 1303，前端在激活流程内不按弹窗登出码处理 1303（MVP2 租户申请 → 激活 E2E 依赖此流程，任务 1.25、4.2）；TOTP 错码新增专用码；`VITE_APP_TITLE=Owl`；共享域名登录先选租户 | T1.1 |
| T-52 | 模板载荷 `{name, checklist{items[]}, is_default}`；设为默认是 `update{is_default:true}`；默认模板不可删除（3103）；`stage` 存于 checklist 根，MVP1 只有 `tenant`；平台模板由运营在 MVP2 维护 | T1.7 |
| D-05 | 上传后初始状态统一为 `validating`，修正架构 G、H 节 | D1.6 |
| D-04、O-C08 | 发布按钮按 consoles §5.2 隐藏（非危险动作），修正 AC-REL-10；高危动作一律双人审批 | D1.9、O1.3 |
| D-06 | 补 `dev.invites.list` / `dev.invites.revoke` | D1.4 |
| D-07、D-08 | D-07：按 mp-developer §5，开发者账号只属于一个租户，`tenant_ref` 取当前账号所属租户，不新增租户列表方法；D-08：补 `dev.hosts.options`（本租户可绑定宿主） | D1.4、D1.10 |
| D-09、D-13 | `auth.password.reset` 两步载荷（申请邮件码 → 带码设新口令）；`verify-email` 统一为 `login` 子模块 | D1.1 |
| D-14 | 「补充材料」从架构 I 节删除，MVP1 不做 | D1.8 |
| D-15 | 灰度比例取 1–100 整数，0 视为未发布；滑块最小 1 | D1.9 |
| D-16、D-17、D-18 | `upload_sessions.*` 补进 authn-authz 最小权限；下载按 query 门控（隐藏）；`dev.versions.get` 返回 `submitted_by` 与 `can_withdraw` | D1.6、D1.7 |
| D-20 | 删除组织守卫改为 3103（`details.reason=org_has_apps`），修正 AC-ORG-08 | D1.4 |
| D-21、D-22 | MFA 规则（Owner / Admin 强制，不可关闭）与字段长度、口令强度写进 authn-authz 与 catalog 载荷约束 | D1.1、D1.11 |
| O-G04、O-G24 | 补 `admin.apps.unsuspend`；`admin.host_apps.keys.revoke` 的入口放在 MVP2 `tenants_detail`，MVP1 在 `check-route-methods` 例外表登记 | O1.3 |
| O-G08、O-G12 | 首次 TOTP 登记复用 f8 D6 `mfa-enroll` 子模块（f8 已实现，只需文档承认）；TOTP 错码与 T-46 共用 | O1.1 |
| O-C09 | 解除 `platform_offline` 按 state-machines §3 只给 PlatformAdmin，收紧 permissions.json | O1.3 |
| O-C14、O-C22、O-C24、O-G19、O-G22 | permissions.json 按现结构（`roleSets`、`methods`）修正附录 A；PlatformAdmin 不含运维方法（以 permissions.json 为准，修正 authn-authz §4）；approvals 路由角色写成显式列表；种子角色与种子策略只读；补 `admin.users.*` 载荷 | O1.4 |

### D4. 计划 §3.1 引用但 §5.1 未列出的缺口，以及本 change 新发现的缺口（待确认）
- **D-12**（`orgs_create` 路由不存在）：沿用原型做法，工作台空状态跳 `orgs` 并打开创建表单，不新增路由；修正 consoles §4。
- **D-10**（账号资料与语言不能修改）：MVP1 账号页资料只读、语言只在本地切换；是否补 `auth.profile.update` 留到 MVP2。
- **D-02**（能力申请入口错位）：计划 §5.3 归 MVP3，但 §3.1 的 D1.5 引用了它。已核对 consoles §6.1 / §7.4 与 AC-APP-06，没有文档要求 MVP1 提供该入口，因此**MVP1 不提供能力 / scope 申请入口**（`dev.apps.capabilities.request` 在 `route-methods-deferred.json` 登记为 mvp3），入口随 MVP3 的 credentials / 概览页签交付；计划 D1.5 的缺口列应删去 D-02。
- **MVP1-A（已裁决：用户 2026-11-02 选方案 1，MVP1 交付最小审批页）双人审批闭环**：O1.3 的 `admin.apps.force_offline` 在 permissions.json 带 `secondApprover`，返回 3902 生成待审批记录；`approvals` 页在 MVP2（计划 O2.5），MVP1 期间无人能批准，审批 24 h 后过期（state-machines §8），强制下架实际无法生效。`admin.apps.suspend` 当前没有 `secondApprover`，但 D-04 / O-C08 的建议裁决是「高危动作一律双人审批」，若采纳也会落入同一问题。建议裁决（二选一）：
  1. **推荐**：MVP1 提前交付最小 `approvals` 页（`admin.approvals.list` + `approve` / `reject`，本人发起的行禁用，批准需 step-up），只覆盖 MVP1 会产生审批的动作；MVP2 再补过滤、详情与顶栏徽标。
  2. MVP1 运营 `apps` 页不提供强制下架（及需双人审批的封禁），平台处置在 MVP1 期间走租户面 `tenant.apps.force_offline`。
  已按方案 1 落实：ops spec「MVP1 最小审批页」、任务 5.7。`admin.apps.suspend` 是否补 `secondApprover` 仍随 D-04 / O-C08 在任务 1.23 中确认。
- **MVP1-B（已裁决：用户 2026-11-02 采纳建议 1 与兜底 2）能力门禁**：发布门禁 `capabilities_approved`（state-machines §4）在 consoles §7.3 中跳转开发者 credentials 页签，而该页签与租户能力裁决（`tenant.apps.capabilities.decide`，计划 T3.1）都在 MVP3。MVP1 版本若声明了未批准能力，发布会被 3300 拦截且无处处理。建议裁决：
  1. MVP1 种子套餐与小程序登记时预批准套餐默认能力 / scope 集合（与 T-01 种子一并交付），`dev.versions.submit_review` 在 MVP1 对超出已批准集合的声明直接返回 3004，使 MVP1 的发布路径不会出现 `capabilities_approved` 失败；
  2. 兜底：MVP1 的发布弹窗对 `capabilities_approved` 门禁只显示说明文案（「声明的能力尚未批准，请联系租户管理员」），不渲染跳转；跳转到 credentials 页签由 MVP3 change 加入。`host_binding` 门禁照常跳转宿主绑定页签。
  - 备选：把能力裁决与 credentials 页签提前到 MVP1。否决：扩大 MVP1 范围，且 scope 目录（T-36）、部分批准（T-22）等缺口属于 MVP3。
- **MVP1-C（新）`dev.versions.upload` 载荷**：catalog 中该方法的 `request_schema` 是响应形状（`{version_ref, state}`），需改为 multipart 字段并把 `{version_ref, state}` 移到 `response_schema`。

### D5. 路由、菜单种子与 `check-route-methods` 的分阶段处理
每个控制台的 `menu-keys.json` 与菜单种子在 MVP1 只包含 MVP1 路由（含常量路由）。`check-route-methods` 断言「每个 catalog 写方法都有页面入口」会因 MVP2+ 方法失败，因此新增 `web/scripts/route-methods-deferred.json`：按 `{method: "mvp2"|"mvp3"|…}` 登记尚未交付的方法，脚本对登记项豁免，并要求登记项的 MVP 晚于当前 `VITE_MP_STAGE`。每个后续 MVP change 删除自己的登记项。
- 备选：MVP1 就建出全部路由的占位页。否决：占位页会出现在菜单里，与角色矩阵 E2E 冲突。

### D6. 页面文件与服务层
- 页面按 elegant-router 目录约定：开发者 `views/{home,orgs,orgs/detail/[org],apps,apps/create,apps/detail/[app],versions/upload/[app],versions/detail/[ver],account}`、`views/invites-accept`；租户 `views/{home,host-apps,host-apps/detail/[host],host-bindings,developer-orgs,reviews,reviews/detail/[id],review-templates,apps,apps/detail/[app],members,settings}`；运营 `views/{home,apps,users,access/roles,access/menus,access/policies}`。详情页签用 `?tab=` + `modules/*.vue`。
- `src/service/api/<domain>.ts` 只包一层 `flat(() => api.<method>(…))`，不写业务逻辑；页面状态全部经 `useList` / `useMutation` 与 §11 组件。
- 页面级公共组件放 `packages/shared/src/components/`：`ScanReport`、`StatusTag`（枚举 → `labels.*`）、`ConfirmReasonDialog`（原因 + 可选「输入名称确认」）、`CountdownCell`（due_at / 自动释放 / rotating）。

### D7. MFA step-up 统一在 `useMutation` 外层处理
租户 `tenant.host_apps.keys.*`、`tenant.settings.update`、`tenant.members.change_role` 与运营全部 `admin.*` 写操作可能返回 `1104` + `challenge_id`。在 `packages/shared` 增加 `withStepUp(mutation)`：捕获 1104 → 弹 TOTP 对话框 → 按 authn-authz §7 完成挑战 → 以同一 `request_id` 重放原请求。页面不各自处理 1104。
- 备选：在 f8 的 `useMutation` 内处理。否决：会修改底座行为；放在页面公共层，MVP4 加固时再评估下沉。

### D8. 上传实现
- 预检用 `JSZip` 只读目录；sha256 用 WebCrypto 在 Web Worker 中计算，避免 40 MB 包阻塞主线程。
- 分片：并发 3、失败片指数退避 3 次；会话写 `useUploadSessionStore`（`localStg`，24 h）。
- 单请求路径用 multipart，`request_id` 放表单字段，重试复用（AC-VER-06/07）。

### D9. 开发与联调顺序
第 2–6 周对 `web/e2e/mock-server` 开发，mock 按第 1 阶段裁决后的 catalog 载荷补 MVP1 方法 fixture（含 3201、3202、3204、3300、3303、3901、3902、1304、1603）；第 7 周起 E2E 切到 MVP1 后端测试实例与种子账号（三面各角色一个账号）。mock 样本从后端契约测试 fixture 导出，避免两份漂移。

## Risks / Trade-offs

- [MVP1 后端方法延期] → 页面对 mock 先行完成；闸口 MVP1-W 只认真实后端 E2E，延期时闸口顺延，不以 mock 结果过闸。
- [第 1 阶段裁决拖延，载荷仍为 `x-loose`] → 表单规则无法生成；以 T-01、T-07、T-20、T-52、D-05、MVP1-C 为阻塞项，其余缺口允许在第 2 阶段并行关闭，但对应页面任务标「依赖」并顺延。
- [T-01 种子未改，版本滞留 `platform_review`] → E2E 主链路断言「租户通过后版本为 `approved`」，种子错误时闸口必然失败。
- [MVP1-B 种子未预批默认能力集] → 主链路 E2E 用只声明默认能力的样例包，另加一条声明额外能力的用例断言提审返回 3004。
- [MVP1 最小审批页与 MVP2 完整版重复建设] → 最小版只含列表与批准 / 驳回，组件按 MVP2 完整版的结构编写，MVP2 只追加过滤、详情与顶栏徽标。
- [公共审核组件过早抽象] → 适配接口只包含 consoles §7.2 两面共有的方法；抽审、实时窗等运营专有部分在 MVP2 以插槽扩展。
- [三语正文工作量] → 每个页面任务同时提交 zh-CN 词条与 en-US / ja-JP 译文，key 完整性 CI 每个 PR 都跑，不在最后集中补。

## Migration Plan

全新页面，无数据迁移。上线顺序：第 1–2 周契约裁决与 SDK 再生成 → 第 2–6 周三条泳道并行开发（mock）→ 第 7–8 周对接 MVP1 后端测试实例 → 第 9–10 周验收与 MVP1-W 闸口。菜单种子随前端 `menu-keys.json` 同一 PR 更新。回滚：切回上一版静态产物目录，并回退菜单种子到 F 期版本（页面路由与种子同时回退，避免菜单指向不存在的路由）。

## Open Questions

- 上架绑定驳回、开发者组织封禁时原因是否必填（catalog 载荷为 `x-loose`，原型按必填演示）：只影响表单校验规则，由第 1 阶段载荷补齐时一并确定，页面已用原因对话框承载。
