# Harmony 冷启动清单入口

Dimina 1.8.0 的 Harmony `DMPRemoteUpdateManager.parseManifest` 会在下载前拒绝空 `path`。本机 PostgreSQL 合同用真实清单令牌绑定 `platform=harmony` 的设备，请求已发布的稳定版。旧代码返回 HTTP 200，入口断言失败，实际值为空字符串。

现在 Harmony 和 iOS 都用令牌绑定的设备平台选择入口，读取命中发布槽位的包配置。合同复验 Harmony 的 `pages/index` 和 Android 的空 `path`，并核对 iOS 候选版入口、包签名、令牌作用域及轮换。全套 15 项通过。实际 Harmony 设备冷启动由 F7 11.2 验收。

```sh
cargo test --offline --locked -p mp-server --no-default-features \
  --features miniapp-distribution,miniapp-sdk-oauth \
  --test manifest_token_repository_postgres_contract_test
```

本机复验需为合同设置隔离的 `TEST_DATABASE_URL` 与 `MP_TEST_REDIS_URL`，分别使用 PostgreSQL 17.12 和 Redis 8.12.0。
