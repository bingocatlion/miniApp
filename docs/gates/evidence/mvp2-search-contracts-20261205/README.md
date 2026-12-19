# MVP2 搜索契约验收

2026-12-05 完成 `mvp2-search-backend` 1.1，OpenSpec 进度为 1/10。目录哈希为 `87525d42`。

## 验证结果

| 验证 | 结果 |
| --- | --- |
| `node scripts/gen-sdk.mjs --check`、产品/详细设计和 ADR 检查 | 通过 |
| `node --test scripts/contract/*.test.mjs` | 53 项通过 |
| `cargo test --locked -p mp-contract --features server` | 292 项通过 |
| `pnpm --dir sdk/console-sdk exec vitest run` | 214 项通过 |
| `mp-sdk-core` WASM `management-dev,management-tenant` | Node 运行 6 项通过，开发者与租户绑定分别编译通过 |
| 生成的 TypeScript 类型检查、`mp-server` 精简构建检查 | 通过 |

回归初次运行分别发现查询 `q` 非必填、Rust 空 DTO 丢弃查询值、Actix `limit=2` 返回 400、控制台客户端丢失 `fallback`。修复后验证控制台应用、版本与组织的公开结果往返，分发 `next_cursor` 的 `null` 语义，及编码后的中文和日文输入、数字分页、重复参数。

## 后续工作

1.2 接入实际服务的分发宿主签名、控制台权限与组织范围。引擎、数据库和真实发布链路的分阶段验收记录在 2.1–4.3。 [任务清单](../../../../openspec/changes/mvp2-search-backend/tasks.md)
