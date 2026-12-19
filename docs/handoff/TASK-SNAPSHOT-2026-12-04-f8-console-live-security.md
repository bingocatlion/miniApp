# F8 11.3 控制台服务端权限与会话验收

租户控制台使用 `vp build --mode test` 生成临时构建。测试专用 Vite 配置在授权首页挂载验收控件，运行实际应用的认证和 SDK 代码。Chrome 通过回环 HTTPS 访问，`mp-server` 使用独立 Docker PostgreSQL 17 与 Redis。浏览器只访问测试入口。 [浏览器用例](../../web/e2e/console-live-security.mjs) · [测试构建配置](../../web/apps/tenant/tests/fixtures/security.vite.config.ts)

| 用例 | 验收行为 |
| --- | --- |
| J09 | 测试构建以 `VITE_MP_UI_GATES=N` 启用 Auditor 的授权撤销控件。真实 API 返回 HTTP 403、1103，页面显示权限提示并保留登录态。 |
| J10 | 浏览器夹具让 20 条初始请求收到 `1101`，其中一条延迟至首次重放成功后。真实 API 只接收一次刷新，20 条重放均使用轮换后的访问令牌并保留原 trace ID。 |
| 1102 | 通过真实 `auth.logout` 撤销验收会话后，原浏览器发起读取，收到 `1102`。页面静默返回登录表单并删除本地凭据。 |
| 1301 | 将独立数据库的示例租户设为暂停，等租户目录读取新状态。两个并发请求收到 `1301`，页面显示一次提示，确认后回到登录表单并清理凭据。 |

J10 的初始错误由 Playwright 控制时序，刷新令牌轮换和请求重放由真实 F3 API 处理。服务端 JWT 到期边界由 Rust 固定时钟契约用例验证。三面的 Node TypeScript 与 Chrome WASM 管线另跑同一套并发刷新与登出码契约。 [固定时钟用例](../../crates/mp-server/tests/console_chain_order_test.rs) · [三面管线验收](../../web/e2e/console-engine-parity.mjs)

真实浏览器组合用例 4/4 通过，耗时约 57 秒。Rust 服务端契约 6/6、三面管线对照 3/3、租户工作区类型检查通过。开发者、租户与运营的生产构建均拒绝 `VITE_MP_UI_GATES=N`。

F8 进度为 **42/56**。11.4 继续验证真实测试实例上的 TypeScript 与 WASM 管线矩阵。 [F8 任务](../../openspec/changes/f8-console-foundation/tasks.md)
