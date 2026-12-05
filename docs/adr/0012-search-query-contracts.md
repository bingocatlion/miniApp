---
status: accepted
date: 2026-12-05
contracts: [api/catalog.md]
changes: [mvp2-search-backend, mvp2-web-pages]
---
# ADR-0012 搜索查询与公开结果契约

## 背景

搜索设计已规定三条 GET 路由、身份范围和分页。客户端需要分别按应用、版本和组织的公开引用导航，宿主需要沿用 dimina 可读的分发字段。

## 决定

- 目录为三条搜索路由定义查询及结果 DTO。控制台结果通过 `kind` 区分，版本命中提供版本和应用引用。`version_code` 是最近分配的发布版号，未发布时为 `null`。`highlight` 是依次呈现的纯文本片段，每段带 `matched` 标记。
- 控制台响应的 `data` 含 `items` 与 `fallback`，`pagination` 位于信封顶层。SDK 将三者提供在同一个返回对象中。分发响应的 `data` 含 `items` 与 `next_cursor`，结束时 `next_cursor` 为 `null`。分发应用缺少图标或类目时，对应字段为 `null`。

## 后果

Rust、TypeScript 和 OpenAPI 使用同一份目录中的 DTO。控制台 SDK 用类型化查询对象生成 URL 参数，页面可直接按 `kind` 安全渲染并导航。路由的认证、索引查询和验收仍按 OpenSpec 执行。

[API 目录](../detailed-design/api/catalog.md) · [搜索后端设计](../../openspec/changes/mvp2-search-backend/design.md)
