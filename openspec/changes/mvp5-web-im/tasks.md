# Tasks

## 1. 契约裁决与 SDK 再生成（MVP5 第 1–2 周，FE 主导，契约负责人确认）

- [ ] 1.1 关闭推送凭据契约（T-17，design D1）：补 `tenant.host_apps.push_credentials.list`、按通道定义 `put` 载荷与 `provider` 枚举、确认是否进 step-up 清单（authn-authz §7）、确认 feature `im` 关闭时的错误码；更新 catalog §4、`catalog.json`、`permissions.json`、mp-im / mp-identity；验证：catalog 中三个方法载荷非 `x-loose`，租户原型 README T-17 标注已关闭
- [ ] 1.2 关闭实时取证凭据与实时窗（O-G06，及 O-C04 中 realtime 一项，design D3、D4、D7）：在 consoles §6.3 `reviews` / `reviews_detail` 按钮码补 `admin.realtime.credentials.issue`；裁决第二审批后的凭据交付（方案 A / B）并同步 `permissions.json` `secondApprover`、authn-authz §7、SM §8、mp-server §14.6；统一 consoles §7.2 与 console-sdk §8 的实时窗内容定义；修正 consoles §2 `VITE_MP_REALTIME` 默认值；验证：上述文档一致，`check-route-methods` 不再需要 realtime 例外
- [ ] 1.3 补路由与契约（未定义项，design Open Questions）：开发者后台“客服会话”“IM 配额”与运营“IM 审核”提交裁决——补 consoles §6.1 / §6.3 路由与 catalog `dev.*` / `admin.*` 方法后另立 change，或明确移出 MVP5；本 change 不实现页面；验证：前端计划 §2 MVP5 行与 consoles §6 一致，裁决记录附确认人
- [ ] 1.4 确认 realtime SDK 面与 `mp_console_ops` `im` 构建的归属与时间（console-sdk §8、§9，CS-02、CS-03，design D5）；验证：归属写入 console-sdk §8，或在 SDK change 中有对应任务编号
- [ ] 1.5 记录后端依赖：MVP5 后端 `tenant.host_apps.push_credentials.*`（mp-im，feature `im`）、`admin.realtime.credentials.issue` 与 realtime WSS 面、对应审批执行器（后端 change 待建）；f5-im-p2p-runtime 的 IM 运行态；验证：依赖逐项列入 proposal Impact，第 1 阶段评审记录确认后端 change 编号或“待建”状态
- [ ] 1.6 依赖 f1 生成器重新生成 `perm-codes.ts`、`generated/*` 与 console-sdk（含 1.1 新增方法）；验证：`gen-sdk.mjs --check` 通过，`sdk.management.tenant.host_apps.push_credentials.put` 类型可用

## 2. 页面实现（MVP5 第 2–4 周，FE）

### 租户管理后台

- [ ] 2.1 H4.5 推送凭据页签：`web/apps/tenant/src/views/host-apps/detail/modules/push-credentials.vue`，`?tab=push` 按 `hasAuth(put|delete)` 显示，三通道行；1.1 裁决前状态列显示“未知”，裁决后接 `list`；依赖：任务 1.1、MVP5 后端（后端 change 待建）；验证：vitest 页签显隐与回落默认页签用例，Playwright 对 mock 的 TenantHostAdmin / TenantAdmin / 无权限三种角色
- [ ] 2.2 H4.5 上传 / 替换弹窗：按 1.1 载荷生成 `rules.tenant.host_apps.push_credentials.put`，文件凭据只读入内存，成功或关闭即清空（design D2），`1001` 字段回填；验证：vitest 断言提交后表单为空、无 `localStorage` / `sessionStorage` 写入，Playwright 成功与 `1001` 用例
- [ ] 2.3 H4.5 删除：`GatedButton` 危险码、确认框说明离线推送停止、`1103` / `1005` / `1003` / 离线状态；验证：Playwright 对 mock 注入各错误码与离线

### 平台管理后台

- [ ] 2.4 O-G06 实时窗入口与签发：`web/apps/operations/src/views/reviews/modules/realtime-entry.vue`（`reviews` 与 `reviews_detail` 共用），构建常量裁剪、`hasAuth('admin.realtime.credentials.issue')`、确认 + step-up、`3902` 待审批、若 1.2 选方案 A 则在审批 `executed` 后提示可连接；依赖：任务 1.2、mvp4-web-hardening 任务 2.2 与 6.3；验证：Playwright 对 mock 的 `3902` 与成功用例；`VITE_MP_REALTIME=N` 构建产物字符串扫描无 `realtime/credentials` 与 `WebSocket`
- [ ] 2.5 consoles §7.2 实时窗抽屉：`modules/realtime-drawer.vue`，只读、连接状态四态、`expires_at` 倒计时、到期断开与重新签发、关闭即 `disconnect()`、token 只在内存（design D6）；事件列表按 1.2 裁决接入；依赖：任务 1.4 的 realtime SDK 面；验证：组件测试以 `RealtimeSurface` mock 覆盖四态与到期，vitest 断言存储中无 token
- [ ] 2.6 realtime 与 HTTP 互不影响：HTTP 刷新失败不断开 realtime、WSS 断线不影响复核操作且无轮询回退；验证：Playwright 对 mock（CS-03 场景）全绿

### 共通

- [ ] 2.7 i18n：推送凭据（通道名、字段、删除确认、IM 未开启）、实时窗（连接状态、到期、待审批、重新签发）三语正文词条；验证：契约测试三语 key 集合相等，页面无中文硬编码
- [ ] 2.8 a11y：推送凭据弹窗与实时窗抽屉焦点陷阱与归还、连接状态不只用颜色、倒计时 `aria-live="polite"`；验证：axe 对 `host-apps_detail?tab=push` 与带抽屉的 `reviews` 零 serious / critical

## 3. 验收与闸口（MVP5 第 4–5 周，FE + QA）

- [ ] 3.1 E2E：推送凭据主路径（上传、替换、删除）与实时窗主路径（签发 → 连接 → 到期），外加 §11 状态（loading、error 可重试、403、1005、offline），对开启 feature `im` 的测试实例运行；依赖：MVP5 后端（后端 change 待建）；验证：`web/e2e` 报告全绿并归档
- [ ] 3.2 角色矩阵参数化 E2E：按 `permissions.json` 计算租户与平台各角色 `buttons[]`，验证推送凭据页签与实时窗入口的显隐、删除按钮禁用、直接访问 URL 返回 403；验证：矩阵报告全绿
- [ ] 3.3 `check-route-methods`（realtime 例外按 1.2 消除）与 `check-menu-seed`（本 change 不新增路由，key 集合不变）；验证：CI 绿
- [ ] 3.4 默认构建回归：`VITE_MP_REALTIME=N` 的 operations 产物体积与 MVP4 基线一致、无 WSS 代码；`VITE_MP_REALTIME=Y` 的 ops wasm ≤ 650 KB；验证：CI 体积报告与字符串扫描通过
- [ ] 3.5 三语 key 完整性与 Owl 品牌检查（无 `MP` 对外名称）；验证：契约测试与字符串扫描通过
- [ ] 3.6 **MVP5-W 闸口**：推送凭据页签、实时窗（或按 design 风险条目记录的豁免）、默认构建回归全部通过，1.3 的未定义项有书面裁决；验证：MVP5-W 评审记录附 3.1–3.5 报告
