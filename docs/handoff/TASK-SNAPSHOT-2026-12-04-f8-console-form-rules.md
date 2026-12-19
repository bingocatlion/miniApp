# F8 3.2 控制台表单规则与权限契约

`node scripts/gen-sdk.mjs` 从同一份 catalog 生成 262 个方法的表单规则、权限码和权限文案 ID。`@mp/web-shared` 通过 `rules[PERM.auth.register]` 为 `NForm` 提供规则，生成器读取请求字段声明的必填、类型、长度、范围和正则，保留对象及数组结构。`x-loose` 的载荷生成空规则。 `error.*` 文案键继续来自错误码词典。 [表单用法](../detailed-design/frontend/consoles.md#11-状态与错误呈现跨面统一) · [生成入口](../../scripts/gen-sdk.mjs)

生成测试用声明了长度和正则的结构化样本验证字段转换。实际契约测试核对方法 ID 全集、服务端错误文案键及登录请求的必填字段。首次检查记录了规则生成器尚未实现及缺少 `form-rules.ts` 的失败。实现后生成器 `--check` 通过，catalog 工具测试 49 项、前端 Vitest 169 项及全工作区类型检查通过。 [转换测试](../../scripts/contract/gen-form-rules.test.mjs) · [契约测试](../../web/packages/shared/tests/catalog-forms.test.ts)

F8 进度为 **48/56**。 [任务清单](../../openspec/changes/f8-console-foundation/tasks.md)
