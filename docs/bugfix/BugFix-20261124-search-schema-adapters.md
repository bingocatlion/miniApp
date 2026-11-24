# 建搜索索引时丢失 facet 和语言设置

## 现象

真实 Typesense 27.1 拒绝新租户索引，错误指出 `tenant_id` 同时被配置为 facet 和不可索引。真实 Meilisearch 1.12.8 建立了索引，但读回的 `searchableAttributes` 缺少 `name_ja`。

## 修复

Typesense 字段按全文搜索、过滤、排序或向量用途开启索引，并传递 facet、sort 和 locale。Meilisearch 等待创建完成、提交一条字段设置任务，并在任务成功后返回。任务失败通过适配器错误返回。

## 防回归

`search_projection_schema_contract_test` 分别通过实际引擎建三类租户索引并读回设置。校验租户过滤、generation、三类排序字段与小程序语言字段，确保重复地区语言只生成一组字段。
