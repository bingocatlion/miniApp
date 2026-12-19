# 接口契约接入指南

服务端（F2）、Rust SDK（F6）和控制台（F8）共用同一份 API catalog。新增或修改契约时，按 ADR 流程更新单源，再重新生成调用代码、权限常量和 OpenAPI。[API catalog](../detailed-design/api/catalog.md) · [ADR-0004](../adr/0004-adr-process.md) · [ADR-0005](../adr/0005-catalog-http-column-normalized.md)

## F2 服务端挂载

从 `mp_contract` 导入方法标记及请求和响应类型，实现 `mp_contract::server::Handle<M>`，然后在对应的 API 面调用 `surfaces::mount_method::<M, _>(cfg, scope_prefix, handler)`。HTTP 方法、路径、方法 ID、DTO 和适用的 API 面均从 `MethodSpec` 读取。需要认证、权限或幂等时，按该面的契约组合已有装饰器。[mp-server 可编译示例](../server/README.md#挂载-catalog-方法)

公开语言列表的实际入口实现了 `Handle<PublicLocalesGet>`，并在公开面调用 `surfaces::mount_method::<PublicLocalesGet, _>(cfg, prefix, Locales)`。`mp-server routes --json` 会输出 `{"surface":"public","id":"public.locales.get"}`。Actix 挂载回归用例另行验证了已挂载路由能处理请求、未挂载路由返回 404。[公开面实现](../../crates/mp-server/src/surfaces/public_website.rs) · [挂载回归](../../crates/mp-contract/tests/mount_test.rs)

Rust 代码通过 `mp_contract::perm` 引用方法对应的权限码。例如 `mp_contract::perm::TENANT_REVIEWS_DECIDE` 对应 `tenant.reviews.decide`。[生成常量](../../crates/mp-contract/src/generated.rs)

## F6 Rust SDK

构建控制台 WASM 时按 API 面启用 `mp-sdk-core` 的 `management-dev`、`management-tenant` 或 `management-ops` feature。生成的管理方法接收 `Transport` 并复用 `mp-contract` 的 DTO。以租户审核为例，启用 `management-tenant` 后使用 `mp_sdk_core::management::generated::tenant::reviews::decide(&transport, id, body).await`。Native 宿主构建使用宿主 SDK 的 feature 集合。[管理模块](../../sdk/core/src/management/mod.rs) · [租户生成方法](../../sdk/core/src/management/generated/tenant.rs)

## F8 控制台

从 `@mp/console-sdk` 导入 `initConsoleSdk`、DTO 和 `PERM`。用租户实例的 `sdk.management.reviews.decide(id, body)` 调用方法。Vue 应用也可以从 `@mp/web-shared` 导入 `PERM`，用同一权限码声明按钮权限。[控制台 SDK](../../sdk/console-sdk/src/index.ts) · [管理实例和认证说明](../detailed-design/sdk/console-sdk.md)

```vue
<script setup lang="ts">
import { PERM } from '@mp/web-shared';
</script>

<template>
  <button v-auth="PERM.tenant.reviews.decide">提交审核结果</button>
</template>
```

## 搜索契约

两个控制台通过类型化的查询对象调用搜索。SDK 返回 `{ items, fallback, pagination }`。`fallback` 表示本次查询使用了 PostgreSQL，分页大小以响应的 `pagination.page_size` 为准，兜底时每页最多 20 项。各项通过 `kind` 分辨，版本项用 `app_id` 和 `version_id` 导航，未发布版本的 `version_code` 为 `null`。组织项用 `org_id` 导航。以纯文本渲染 `highlight`，再根据 `matched` 设置命中样式。

```ts
const page = await sdk.management.search({ q: '天气预报', type: 'versions', page: 1 });
```

分发搜索通过 Host Query 签名提交 `host`、`ts` 和 `sign`，响应从 `data.items` 读取。用同一查询和身份提交 `data.next_cursor` 继续分页，`null` 表示结束。上线和真实接口验收进度见任务清单。 [目录与完整字段](../detailed-design/api/catalog.md#10-搜索-dto) · [搜索任务](../../openspec/changes/mvp2-search-backend/tasks.md)

## 重新生成与验证

在仓库根目录更新契约后执行以下命令。`--check` 会重新计算生成结果，存在漂移时退出失败。

```sh
node scripts/gen-sdk.mjs
node scripts/gen-sdk.mjs --check
node scripts/dd/product-check.mjs
```

OpenAPI 的安全声明描述请求头和查询参数中的凭据。通过正文认证的接口会说明所需字段。`POST /oauth2/token` 由两个方法共用，表单用 `.sdk` 客户端 ID 区分 SDK 分支，`x-shared-methods` 保留设备方法 ID。[OpenAPI](openapi.json) · [OAuth 客户端认证](../detailed-design/services/mp-auth.md#8-客户端认证oauthclientauth-中间件)

```sh
npx --yes @redocly/cli@2.87.0 lint docs/contracts/openapi.json
```

使用当前服务端的路由清单生成实现覆盖率。多面的 catalog 方法需挂载全部声明面才计入 `implemented`，没有 HTTP 路由的条目为 `no_route`。JSON 保留每个方法的面级状态，Markdown 提供计数摘要。[覆盖率脚本](../../scripts/contract/coverage.mjs)

```sh
report_dir=$(mktemp -d)
cargo run --locked --quiet -p mp-server --bin mp-server -- routes --json > "$report_dir/routes.json"
node scripts/contract/coverage.mjs --routes "$report_dir/routes.json" --out "$report_dir/current"
```

可用同一份路由清单复现第一项挂载对计数的影响。`empty` 使用空路由集合，`one-mounted` 从实际清单中选取单面的 `public.locales.get`。对当前 262 项契约，输出依次为 `0/261/1` 和 `1/260/1`（`implemented/unimplemented/no_route`）。全量挂载统计读 `current`。

```sh
node scripts/contract/coverage.mjs --out "$report_dir/empty"
jq '[.[] | select(.surface == "public" and .id == "public.locales.get")] | if length == 1 then . else error("missing public.locales.get") end' \
  "$report_dir/routes.json" > "$report_dir/one-route.json"
node scripts/contract/coverage.mjs --routes "$report_dir/one-route.json" --out "$report_dir/one-mounted"
```
