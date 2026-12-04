# F8 11.4 控制台 SDK 真实服务矩阵

本地 Playwright 在开发者、租户和运营三面分别显式选择 TypeScript 与 WASM，六个单元全部通过。每个单元使用两套新迁移的 PostgreSQL 17、Redis 和实际 API。浏览器只访问回环网关，操作员通过正式 MFA 路径取得凭据。 [验收脚本](../../web/e2e/console-live-engine-matrix.mjs)

同轮复验的请求管线对照为 3/3，安全旅程为 8/8。OpenSpec 后端实施完成 16/16，F8 完成 54/56，11.4 已验收。

| 验收项 | 真实服务矩阵覆盖 |
| --- | --- |
| CS-01 | 核对选择的引擎、对应 WASM 资源、HTTP-only 状态、WebSocket 和 IndexedDB |
| CS-04 | 不同面的有效凭据经真实 API 返回 1102 |
| CS-05 | 主环境刷新等待期间，第二环境用自己的凭据成功读取资料 |
| CS-06 | 回环网关控制初始 `1101` 响应顺序，真实 API 接收一次刷新并接受 20 次重放 |
| CS-07 | 回环网关提供一次 `1003`，真实 `auth.logout` 重试复用请求 ID。另一次真实退出提交时延迟响应，检查浏览器超时后只发出一次写请求 |
| CS-08 | 开发者元数据更新和租户审核裁决在两个引擎均验证 3901、当前修订 4、成功修订 5 和回放。运营封禁得到真实 202/3902，回放保留同一审批标识，先读到 `pending`，第二人批准后读到 `executed` |
| CS-09 | 真实 API 验证两引擎的角色、按钮码、业务响应、重放和数据库提交次数。另复跑 Node TS 与 Chrome WASM 的三面对照，核对契约请求头、错误、重试次数、查询和正文 |
| CS-13 | 真实会话撤销与跨面令牌触发 1102 静默登出。G4 补验真实 1301、1303 弹窗与 1100 保留会话，真实账号停用后的新登录返回 1200，认证请求的 1200 弹窗由浏览器夹具覆盖 |

回环网关控制首批 `1101` 的顺序，提供一次 `1003` 并延迟已提交的退出响应，用于复现并发和超时。会话签发、刷新、重放、退出、修订冲突、审批信封和裁决均由真实 API 执行。每个引擎的两个环境独立销毁。 [完整管线对照](../../web/e2e/console-engine-parity.mjs) · [安全旅程验收](TASK-SNAPSHOT-2026-12-04-f8-console-live-security.md)

PostgreSQL 回查确认开发者面只写入一份元数据审计和一份成功回执，租户面只写入一份裁决审计和一份成功回执。运营面只创建一份审批、一次执行和一个 R7 任务，两个请求回执分别持久化 202 与 200。批准人与申请人为不同账号。 [数据库回查](../../web/e2e/console-live-write-fixture.mjs) · [审批执行回执](TASK-SNAPSHOT-2026-12-04-tenant-approval-execution.md)

```sh
cd web
node --test e2e/console-live-engine-matrix.mjs
node --test e2e/console-engine-parity.mjs
node --test e2e/console-live-security.mjs
```

[F8 任务](../../openspec/changes/f8-console-foundation/tasks.md) · [后端实施计划](../../openspec/changes/mvp1-console-write-backend/tasks.md)
