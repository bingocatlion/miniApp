# F4 适配器配置任务快照

2026-11-25 完成 1.1。RED 中环境变量未进入统一选择器，高层旧配置也未覆盖低层新配置。GREEN 验证六类环境变量、默认和环境文件、本地覆盖、扁平环境变量与 `APP__*` 的优先级，以及现有存储、搜索、分析和审计调用方读取到同一个选择。默认构建的库测试和配置、搜索及分析启动契约共 362 项通过。存储、缓存、消息总线和审计的 feature 校验继续在 1.2 跟踪。

2026-11-25 完成 1.2。RED 中 `--no-default-features` 进程接收 `direct_s3` 后直到 i18n 初始化才失败。GREEN 验证 `direct_s3` 与 `proxy_s3` 在依赖初始化前以 2 退出并指明 `s3-storage`。未知配置值、Redis 与 NATS feature 缺失也按相同方式报告。默认构建 365 项、无默认 feature 构建 5 项和启用 Redis 与 NATS feature 的配置契约 4 项通过。 [BF-20261125-06](../bugfix/BugFix-20261125-storage-startup-feature-gate.md)
