# D2.2 / T2.4 控制台搜索接入指南

## 请求

| 页面 | 目录方法与 HTTP 路径 | `type` | 查询范围 |
|---|---|---|---|
| D2.2 开发者全局搜索 | `dev.search` · `GET /api/v1/dev/search` | `apps`、`versions` | 当前账号有有效成员关系的组织 |
| T2.4 租户全局搜索 | `tenant.search` · `GET /api/v1/tenant/search` | `apps`、`versions`、`orgs` | 当前认证租户 |

通过相应管理面 SDK 发出查询。`q` 去除两端空白后接受 1 至 64 个字符，`page` 从 1 开始，默认 `page_size=20`。把输入作为普通文本交给生成客户端编码。客户端负责查询词、类型和分页，服务端从登录会话确定租户及组织。关键词或结果类型变化时回到第一页。 [目录方法](../detailed-design/api/catalog.md) · [控制台 SDK](../detailed-design/sdk/console-sdk.md)

```ts
const developerPage = await sdk.management.dev.search({
  q: '天气',
  type: 'versions',
  page: 1,
  page_size: 20,
});

const tenantPage = await sdk.management.tenant.search({
  q: '气象',
  type: 'orgs',
  page: 1,
  page_size: 20,
});
```

## 结果与导航

| `kind` | 公共引用 | D2.2 | T2.4 |
|---|---|---|---|
| `app` | `app_id` | 应用详情 `apps_detail` | 应用详情 |
| `version` | `app_id`、`version_id` | 版本详情 `versions_detail` | 应用详情 `apps_detail?tab=versions` |
| `org` | `org_id` | 开发者搜索无此类型 | 组织详情 |

未发布版本返回 `version_code=null`。用公开引用做导航，版号用于展示。租户端目标路由不在当前角色菜单中时，把结果展示为普通文本。继续使用对应详情接口的权限检查。`highlight` 由 `{text, matched}` 片段组成，按顺序渲染文本并为命中片段应用样式。 [MVP2 页面导航设计](../../openspec/changes/mvp2-web-pages/design.md)

原始 HTTP 成功响应把 `items` 与 `fallback` 放在 `data`，分页位于顶层 `pagination`。生成 SDK 将分页移入返回对象，供调用方直接读取 `items`、`fallback` 和 `pagination`。响应中的 `pagination.page_size` 是实际页大小。收到空数组时按正常的空结果状态展示。 [生成类型](../../sdk/console-sdk/src/generated/types.ts)

## PostgreSQL 回退

配置关闭搜索引擎或已配置的引擎断线时，控制台在 PostgreSQL 可用的情况下继续返回 `code=0`、`fallback=true`，实际页大小值不超过 20。分页使用回包中的 `page`、`page_size`、`total` 和 `total_pages`。

- 应用匹配名称、翻译名称、别名及公开应用引用。
- 版本匹配版本名称及所属应用名称，版号来自该版本最近一次发布。
- 组织匹配显示名称及公开组织引用。

PostgreSQL 对 `%`、`_` 和反斜杠做字面匹配。先按文本相关性排序，同分时按最近更新时间与稳定 ID 排序。引擎恢复后，新查询切回索引并返回 `fallback=false`。切换查询来源时用新响应更新分页和结果。 [搜索服务设计](../detailed-design/services/mp-search.md#8-pg-兜底)

两个控制台继续覆盖空结果、`1001` 参数错误和错误恢复。前端可分别用 mock 覆盖 `3500` 的能力关闭提示与 `3501` 的可重试错误状态。真实控制台降级用例使用成功结果，保留页面的类型和导航语义。分发出口在关闭与断线时分别返回 `3500` 和 `3501`。 [本地双引擎验收](../gates/evidence/mvp2-search-outage-20261205/README.md)
