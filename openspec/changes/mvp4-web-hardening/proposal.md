# Proposal

## Why

MVP1–MVP3 逐页交付了四个前端的业务页面，但高危按钮的“禁用不隐藏”、MFA step-up、`1005` 限流倒计时、离线横幅是各页分别接入的，没有按全部写操作逐项核对；平台的第二审批清单、审批人规则与 `permissions.json` 仍不一致（O-C04、O-C06），`kill.*` 紧急开关没有界面，官网收集个人信息却没有隐私政策与服务条款（W-17）。MVP4（规模与加固，对应旧阶段 P6 除 Harmony 外）要求在发布前把这些横切行为补齐并用 E2E 锁住。

## What Changes

- **H4.1 写操作加固全覆盖（四个前端）**：按 consoles §5.2 的危险动作类别逐个核对“禁用不隐藏 + 原因”；对 authn-authz §7 的 step-up 清单逐个接入 `1104 → auth.mfa.verify → 重放原请求`；全部写操作接入 §11 的 `1005` 倒计时与离线横幅；为每一项写参数化 E2E。
- **H4.2 平台管理后台**：第二审批动作集合、允许审批人与 `permissions.json` 对齐后的页面表现（`3902` 待审批结果、顶栏徽标、`approvals` 的审批资格门控）；`system` 页 `kill.*` 紧急开关面板；限流可视化（`RateLimit-Remaining` 预警与 `1005` 倒计时）。
- **H4.3 官网**：隐私政策、服务条款页面，页脚入口，租户申请表单的同意勾选。
- **H4.4 租户管理后台**：自定义域名下的品牌注入、登录与存储隔离的 E2E。
- **横切审计**：consoles §12 可访问性与响应式（axe 全路由零 serious / critical、键盘可达、768 px / 360 px）；consoles §13 与 console-sdk §9 的体积预算及首屏不加载 wasm 的回归门禁。
- **i18n**：危险动作原因、step-up 弹窗、限流、离线、审批、紧急开关、合规页正文的三语词条。
- H4.5（宿主推送凭据页签，T-17）归 `mvp5-web-im`，本 change 只在高危清单中预留其删除按钮的类别。

不在范围：后端方法与限流、审批执行器的实现（MVP4 后端 change，F 完成后创建）；新业务页面；IM 相关页面（MVP5）。

泳道与工期：FE 主导，MVP4 第 1–8 周。闸口 **MVP4-W**（第 8 周）：四个前端全部写操作的加固 E2E、角色矩阵、a11y 与体积门禁全绿。

## Capabilities

### New Capabilities

本 change 不引入新的能力路径。下列能力由 `mvp1-web-pages` 首次引入（官网由 `mvp2-web-pages` 首次引入），MVP2 及之后的 change 在同一路径下以 ADDED 追加需求；四个 delta 都带 `## Purpose`，因为主规格目录中尚无这些能力：

- `console/website`：官网合规页、申请同意勾选、限流与离线状态、响应式与可访问性。
- `console/developer-console`：开发者后台写操作的危险动作门控、step-up、限流、离线、可访问性与体积预算。
- `console/tenant-console`：租户管理后台同上，外加自定义域名下的品牌、登录与存储隔离。
- `console/ops-console`：平台管理后台同上，外加第二审批表现、审批资格门控、`kill.*` 紧急开关与限流可视化。

### Modified Capabilities

（无）

## Impact

- 代码：`web/apps/{website,developer,tenant,operations}/src/views/**`、`web/packages/shared`（`GatedButton`、`StepUpDialog`、`RateLimitAlert`、`OfflineBanner` 的覆盖与修正）、`web/packages/locales`、`web/e2e`、CI 脚本（`check-danger-gates`、`check-stepup-coverage`）。
- 契约文档：`docs/product/permissions.json`（`secondApprover` 对齐、建议新增 `danger` / `stepUp` 标记）、`security/authn-authz.md` §7、`db/state-machines.md` §8、`services/mp-server.md` §14.6–§14.7、`frontend/consoles.md` §6.4 / §13。
- 依赖：f8-console-foundation（`GatedButton`、`useMutation`、§11 状态组件）；MVP1–MVP3 页面已交付；MVP2 后端 `admin.approvals.*`、`admin.system.settings` 读取（O-G26）；MVP4 后端（第二审批执行器对齐、租户级限流与 `RateLimit-*` 头、step-up 全清单执行，后端 change 待建）。
