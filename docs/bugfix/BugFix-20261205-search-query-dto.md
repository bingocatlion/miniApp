# BF-20261205-SEARCH-QUERY-01 搜索查询与分页解码

旧目录把 `q` 标为可选，Rust 的 `Empty` 请求将传入字段序列化成 `{}`。接上数字 DTO 后，Actix 合同以 `invalid type: string "2", expected i64` 拒绝 `limit=2`。控制台 SDK 分页夹具把 `{items, fallback}` 整体放到 `items`，WASM 解码报告缺少 `fallback`。

显式声明查询 DTO 的 GET 使用 Actix 的 URL 查询解码。签名参数仍由宿主签名入口处理。SDK 把顶层分页合入包含 `items` 数组的 `data` 对象，已有数组分页继续返回 `{items, pagination}`。重复的类型化查询参数返回 400。

测试覆盖日文、加号、数字分页与重复参数，Rust DTO 往返覆盖应用、版本、组织及分发游标。TypeScript 与 WASM 解码测试共同覆盖控制台的 `fallback` 和 `pagination`。 [目录](../detailed-design/api/catalog.md#10-搜索-dto) · [Rust 契约测试](../../crates/mp-contract/tests/search_contract_test.rs)
