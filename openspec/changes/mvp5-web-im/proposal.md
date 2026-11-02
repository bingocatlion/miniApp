# Proposal

## Why

MVP5（IM 产品化，对应旧阶段 P7 产品化部分）要启用 feature `im`。文档为前端只定义了三处界面：租户宿主详情的推送凭据页签（`tenant.host_apps.push_credentials.put/delete`）、运营实时取证凭据签发（`admin.realtime.credentials.issue`）、运营复核工作台的“实时窗”抽屉（consoles §7.2）。这三处都依赖 feature `im` 且契约仍有缺口（T-17、O-G06），需要在后端启用 IM 前把页面行为和缺口一起定下来。

## What Changes

- **H4.5 租户推送凭据页签**（计划 §3.4 编号，归 MVP5；gap T-17）：`host-apps_detail?tab=push`，按 `hasAuth` 显示，上传 / 替换（`tenant.host_apps.push_credentials.put`）与删除（`tenant.host_apps.push_credentials.delete`，危险动作禁用不隐藏），凭据永不回显。
- **运营实时取证凭据签发**（gap O-G06）：`VITE_MP_REALTIME=Y` 构建下，`reviews` / `reviews_detail` 出现“实时窗”入口，调用 `admin.realtime.credentials.issue`，处理第二审批 `3902`。
- **运营复核工作台实时窗抽屉**（consoles §7.2）：只读 NDrawer，显示 realtime 连接状态与凭据到期倒计时，遵守 console-sdk §8 的两面互不影响规则。
- **只记录、不实现**：前端计划 §2 提到的开发者后台“客服会话、配额”与运营“IM 审核”在 consoles §6 没有路由、catalog 没有方法，本 change 不设计页面，只在第 1 阶段任务中提交“补路由与契约”的裁决。
- i18n：推送凭据、实时窗、取证凭据相关三语词条。

不在范围：IM 运行态与 WSS 服务（MVP5 后端）；`mp_console_ops` 加 `im` feature 的 wasm 构建（SDK 侧，归属见 design）；客服会话、IM 配额、IM 内容审核页面（未定义）。

泳道与工期：FE 主导，MVP5 第 1–5 周。闸口 **MVP5-W**（第 5 周）：推送凭据页签与实时窗在 feature `im` 开启的测试实例上通过 E2E，默认构建（`VITE_MP_REALTIME=N`）不含任何 realtime 代码。

## Capabilities

### New Capabilities

本 change 不引入新的能力路径。下列能力由 `mvp1-web-pages` 首次引入，MVP2 及之后的 change 在同一路径下以 ADDED 追加需求；两个 delta 都带 `## Purpose`，因为主规格目录中尚无这些能力：

- `console/tenant-console`：宿主推送凭据页签的显示、写入、删除与错误处理。
- `console/ops-console`：实时取证凭据签发、第二审批表现与复核工作台实时窗抽屉。

### Modified Capabilities

（无）

## Impact

- 代码：`web/apps/tenant/src/views/host-apps/detail/modules/push-credentials.vue`、`web/apps/operations/src/views/reviews/**`（`modules/realtime-drawer.vue`）、`web/packages/locales`、`web/e2e`。
- 契约文档：`docs/contracts/catalog.json`（推送凭据读取方法与载荷，T-17）、`docs/product/permissions.json`（realtime 的 `secondApprover`）、`frontend/consoles.md` §2 / §6 / §7.2、`sdk/console-sdk.md` §8、`services/mp-server.md` §14.6。
- 依赖：mvp4-web-hardening（`GatedButton` 危险码、step-up、`3902` 表现）；MVP5 后端 `tenant.host_apps.push_credentials.*`、`admin.realtime.credentials.issue`、realtime WSS 面与审批执行器（后端 change 待建）；f5-im-p2p-runtime 的 IM 运行态；console-sdk realtime 面（`mp_console_ops` 含 `im`，gzip ≤ 650 KB）。
