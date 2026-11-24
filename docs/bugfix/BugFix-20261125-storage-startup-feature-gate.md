# 存储选择缺少对应 Cargo feature 时继续启动

早期启动校验只检查搜索和分析。使用 `--no-default-features` 构建的进程配置 `STORAGE_BACKEND=direct_s3` 时越过了配置校验。在隔离启动夹具中，进程随后在 i18n 初始化处退出，退出码为 101。

启动时统一验证六类适配器选择。`proxy_s3` 和 `direct_s3` 要求 `s3-storage`。缺失时在初始化依赖前以 2 退出，错误含变量名和 feature 名。缓存、消息总线和数据库审计的 feature 校验使用同一入口。

真实进程契约覆盖两个 S3 选择、未知选择及缺少 Redis 或 NATS feature 的情况。正向契约随 Cargo 配置选用编译进当前构建的适配器。
