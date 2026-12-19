# OpenAPI 鉴权声明和共用 OAuth 表单

F1 4.5 的 OpenAPI 3.1 产物有 282 个 operation。原生成器遗漏安全声明，Redocly 2.87.0 对每个 operation 报出 `security-defined`。共用的 OAuth token 表单还缺少设计规定的 `oneOf`，因为原来的两个宽松请求体有重叠。

控制台路由使用根级 Bearer 声明，登录等入口覆写该要求。分发和 OAuth 路由的声明反映各自的认证方式。签名涉及的多项请求头或查询参数写在同一组，OAuth 换 IM 凭据的两个入口分别要求 Wire2 密钥和证明，Bearer 路径还需要 `X-Device-Session`。OpenAPI 的安全声明和接口描述共同说明凭据放在请求头、查询参数还是正文。[鉴权契约](../detailed-design/api/catalog.md) · [宿主签名](../detailed-design/services/mp-identity.md)

`POST /oauth2/token` 按已有的 `.sdk` 客户端 ID 约定生成两个互斥的请求体分支。机密客户端仍可通过 HTTP Basic 提供客户端 ID。响应可以同时满足两个成功模式，因此保留 `anyOf`。生成物记录 282 个 operation 和 1 个 `x-shared-methods` 条目，覆盖 catalog 中全部 283 个有路由的“方法 × 面”。[ADR-0005](../adr/0005-catalog-http-column-normalized.md) · [实现](../../scripts/contract/gen-openapi.mjs)

两项回归分别复现缺少凭据声明和缺少互斥表单分支。修复后两项均通过，Redocly 为 0 错误。332 项既有警告由示例地址、未引用组件和缺少显式 4xx 响应组成。[回归测试](../../scripts/contract/gen-openapi.test.mjs) · [复跑命令](../contracts/README.md#重新生成与验证)
