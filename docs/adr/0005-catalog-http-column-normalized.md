---
status: accepted
date: 2026-10-30
contracts: [api/catalog.md]
changes: [f1-engineering-foundation]
---
# ADR-0005 catalog HTTP 列规范化：每个方法 ID 一条显式 `METHOD /path`

## 背景

f1 第 1 周对 `api/catalog.md` 全量解析（设计 D3 规定的步骤）时，有 37 行无法机械配对方法 ID 与路由：`CRUD /plans`、`… 等`、只写前缀 `/tenants…`、`GET …` / `DELETE …` 省略号、只写 `:verb` 后缀、路径数少于方法 ID 数。设计 D3 要求以 ADR 修订 catalog，而不是在解析器里写特例。

## 决定

1. HTTP 列中每个方法 ID 对应一个反引号包裹的 `METHOD /path`（或无路由时整列为 `—`），顺序与首列方法 ID 一致；反引号之外与括号内文字只作说明，解析器忽略。
2. 原写法已明确给出的方法与路径一律保留；简写按以下规则展开：`list` → `GET /x`，`get` → `GET /x/{id}`，`create` → `POST /x`，`update` → `PATCH /x/{id}`，`delete` → `DELETE /x/{id}`，`put` → `PUT /x/{key}`，动词 → `POST /x/{id}:verb`。路径参数名沿用该行或同面已有写法（如 `{tnt}`、`{org}`、`{app}`、`{usr}`）。
3. 例外：`admin.system.health`、`admin.system.metrics`、`admin.system.settings` 分别为 `GET /health`、`GET /metrics`、`PATCH /settings`（运营面前缀下，与根路径 `/api/v1/health/*`、`/metrics` 不冲突）；`admin.search.indexes.health` 为 `GET /search/health`。
4. 同一路由可被两个方法 ID 共用的情况只有 `oauth.token` 与 `oauth.token.device`（`POST /oauth2/token`，按 `client_id` 区分），解析器允许且仅允许 `oauth.*` 面出现共用路由。

## 后果

catalog 每行可机械解析，生成器无特例。方法 ID 不变（仍为 262 个），只补全路由，不改任何载荷、角色与幂等列。

## 影响的契约文件

`docs/detailed-design/api/catalog.md`（37 行 HTTP 列）。
