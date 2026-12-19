# 小程序元数据更新契约验收

开发者 `PATCH /api/v1/dev/apps/{app}` 在 catalog 中声明 `expected_revision`，并为名称、描述、图标和类目生成可选提交字段。响应声明公开小程序 ID、更新后的元数据和 `revision`。权限继续由 Editor+ 的种子控制。 [API 清单](../detailed-design/api/catalog.md)

契约断言首次运行在修订标记上得到 `false !== true`。同步生成物后，校验通过 50 项契约脚本、带 `server` 特性的 284 项 Rust 路由合同、SDK 类型检查和 213 项 SDK 测试。Rust 路由合同验证未挂载路由的回退行为。 [契约断言](../../scripts/contract/parse-catalog.test.mjs)

本阶段完成 OpenSpec 1.1。真实写入、数据隔离、冲突和幂等回放由 1.2 与 1.3 验收。 [实施清单](../../openspec/changes/mvp1-console-write-backend/tasks.md)
