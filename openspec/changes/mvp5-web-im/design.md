# Design

## Context

动机见 proposal.md，可观察行为见 `specs/console/*/spec.md`。权威设计：`frontend/consoles.md` §2（`VITE_MP_REALTIME`）、§6.2（`host-apps_detail` 推送凭据页签）、§7.2（实时窗）；`sdk/console-sdk.md` §8（realtime 面）与 §9（`mp_console_ops` P7 起 ≤ 650 KB）；`services/mp-im.md`（推送凭据由 mp-im 实现，ADR-0001）、`services/mp-identity.md`（`push_credential` 存储与 KMS 加密，明文永不返回）；catalog §4–§5。

文档实际给前端的定义很少：
- 推送凭据：catalog 只有 `put` / `delete`，载荷 `x-loose`，没有读取方法，页面无法知道哪个通道已配置（T-17）。
- 实时取证凭据：catalog 有方法与响应 `{token, expires_at, url}`，但没有路由（O-G06）；catalog.md 标注“第二审批”，authn-authz §7 与 SM §8 的第二审批清单却没有它（O-C04）。
- 实时窗内容两处说法不同：consoles §7.2 为“该租户审核员的实时领取 / 裁决事件”，console-sdk §8 为 `openReviewWindow(appId)` “只读预览会话”。
- consoles §2 表中 operations 的 `VITE_MP_REALTIME` 值为 `Y`，说明列与 console-sdk §8 却写“默认构建仍 `N`”。
- 前端计划 §2 的开发者“客服会话、配额”与运营“IM 审核”：consoles §6 无路由、catalog 无 `dev.im.*` / `admin.im.*` 方法；mp-im 只提到搬迁 `admin_moderation.rs`、`admin_reports.rs`。

## Goals / Non-Goals

**Goals:**
- 只实现文档已定义的三处界面，并把未定义部分全部转成第 1 阶段的裁决任务，不在页面里假设契约。
- 默认构建（`VITE_MP_REALTIME=N`）与 MVP4 产物在体积和行为上完全一致。

**Non-Goals:**
- 客服会话、IM 配额、IM 内容审核页面（未定义，见 Open Questions）。
- realtime 面 SDK 实现与 `mp_console_ops` 的 `im` 构建（SDK 侧，见 D5）。
- IM 运行态、WSS 服务与推送投递（MVP5 后端、f5）。

## Decisions

### D1. 推送凭据页签先按“无读取方法”实现，补读取后再显示状态（T-17，待确认）
建议裁决方向：补 `tenant.host_apps.push_credentials.list`（`GET /host-apps/{host}/push`，返回 `[{provider, configured_at, revision}]`，不含任何凭据内容），并为 `put` 定义按通道区分的载荷（APNs：`key_id`、`team_id`、`bundle_id`、`.p8` 内容、环境；FCM：service account JSON；Harmony：`app_id`、`client_id`、`client_secret`），`provider` 枚举定为 `apns | fcm | harmony`。页面在裁决前每行状态显示“未知”，裁决后显示“已配置 / 未配置”与配置时间；规格只约束不回显，不约束状态列，因此两种实现都满足规格。
- 是否把 `push_credentials.put/delete` 加入 step-up 清单：凭据属于密钥类，建议加入 authn-authz §7；若加入，页面由 MVP4 的 `StepUpDialog` 自动处理，无需改动。
- feature `im` 关闭时这两个方法返回什么（`3800 ImDisabled` 还是路由 404）未定义；建议统一为 `3800`，页签显示 EmptyState“IM 未开启”。

### D2. 推送凭据表单不进 Pinia、不持久化
表单状态只在弹窗组件内（`shallowRef`），提交成功或关闭弹窗即清空；文件类凭据（`.p8`、JSON）用 `FileReader` 读入内存，不经 `URL.createObjectURL`。理由：mp-identity 规定明文永不返回，前端不应成为唯一留存明文的地方。

### D3. 实时窗入口不建路由，作为 `reviews` / `reviews_detail` 内抽屉（O-G06）
沿用 consoles §7.2 与运营原型的做法。`admin.realtime.credentials.issue` 没有独立页面入口，`check-route-methods` 需要登记例外（同 O-G04 的处理方式），在 consoles §6.3 `reviews` 行的按钮码中补写该方法即可消除例外，作为任务 1.2 的一部分。

### D4. 第二审批后的凭据交付（O-G06 / O-C04，待确认）
`admin.realtime.credentials.issue` 若走第二审批，审批人批准后系统“以审批人身份幂等执行原动作”（mp-server §14.6），签发出的 `{token, url}` 交给谁未定义。建议二选一：
- A：审批通过后发起人重新调用 `issue`，服务端发现同一 `resource_ref` 有 `executed` 且未过期的审批即直接签发（审批作为授权票据）。
- B：从第二审批清单中移除 `issue`，改为单人 + step-up + 审计（与 SM §8、authn-authz §7 一致）。
规格只约束“`3902` 时显示待审批且不连接”“成功返回时连接”，两种方案都满足；前端在 A 方案下需要在审批 `executed` 后提示“可连接”，属于任务 2.4 的分支。

### D5. realtime 面 SDK 与构建归属
页面只通过 `useSdk().realtime`（console-sdk §8 接口）使用 realtime；`VITE_MP_REALTIME=N` 时 `realtime` 为 `undefined`，抽屉组件以动态 `import()` 引入并由构建时常量裁剪，保证默认产物不含 WSS 代码。`mp_console_ops` 加 `im,client-storage-indexeddb` feature 的 wasm 构建与 CS-02 / CS-03 属于 SDK 工作，本 change 只列为依赖（任务 1.4 确认归属）。

### D6. 取证 token 只在内存中
`token` 由 `CredentialProvider` 闭包持有，不进 Pinia、不写存储、不出现在 DOM；抽屉关闭或 `expires_at` 到达即丢弃。理由：它是独立于运营 JWT 的取证会话凭据（console-sdk §8），泄露后可旁听审核事件。

### D7. 实时窗内容以裁决为准（待确认）
抽屉框架（连接状态、到期倒计时、只读事件列表）先实现；事件的具体内容（审核员领取 / 裁决事件，还是小程序只读预览）等任务 1.2 裁决后再接入，规格不约束事件字段。

## Risks / Trade-offs

- [T-17 迟迟不裁决] → 页签以“状态未知”上线，功能可用（替换 / 删除），闸口记录豁免；不阻塞 MVP5-W。
- [O-G06 / O-C04 不裁决] → 实时窗保持 `VITE_MP_REALTIME=N` 发布，MVP5-W 只验收推送凭据页签与默认构建无 realtime 代码；实时窗验收延后并记录。
- [realtime SDK 面未就绪] → 抽屉组件对 `RealtimeSurface` 接口写 mock 实现做组件测试；E2E 等 SDK 与后端到位。
- [ops wasm 加 `im` 后体积 ≤ 650 KB 超限] → 由 SDK 侧处理；`VITE_MP_REALTIME=Y` 构建单独出包，不影响默认包。

## Migration Plan

无数据迁移。默认构建保持 `VITE_MP_REALTIME=N`；运营环境需要实时窗时单独发布 `VITE_MP_REALTIME=Y` 的 operations 产物。回滚即切回默认构建产物。租户推送凭据页签随 tenant 应用发布，按 `hasAuth` 显示，后端未开启 `im` 时不影响其他页签。

## Open Questions

以下条目需要先补路由与契约，本 change 不设计页面（任务 1.3 跟踪）：
- 开发者后台“客服会话”：consoles §6.1 无路由，catalog 无 `dev.*` IM 方法；客服会话目前只有开放面 `open.im.messages.send`（开发者服务器调用）。
- 开发者后台“IM 配额”：套餐有 `im_tier`、`max_messages_month`，但 `dev.usage.get` 的返回结构（D-11，MVP2）未说明是否含 IM 用量。
- 运营“IM 审核”：mp-im §6 有审核队列、举报与封禁会话，但 catalog 无 `admin.im.*` 方法，consoles §6.3 无路由。
- consoles §2 中 operations `VITE_MP_REALTIME` 的默认值（表格 `Y`、说明 `N`）以哪个为准；本 change 按 `N` 实施。
