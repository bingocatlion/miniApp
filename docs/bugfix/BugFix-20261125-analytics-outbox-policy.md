# BF-20261125-30 分析 outbox 批次与保留期

`ANALYTICS_FLUSH_BATCH` 和 `ANALYTICS_OUTBOX_RETENTION_DAYS` 已在设计中定义。原先 flusher 领取固定批量，逐行和整月回收各自使用固定的 7 天保留期。整月回收的 SQL 接受等于截止时间的记录，逐行回收采用严格早于。补配置时还复现扁平段的环境变量无法按数字反序列化。

应用装配把经过校验的 outbox 配置传给 flusher 和 partition maintainer。flusher 的调度阈值和 SQL 领取数共用配置。月分区回收按相同天数考虑分区截止日，同时用 PostgreSQL 的微秒精度保持严格截止边界。数字字段复用配置库的类型转换。

配置契约覆盖两套 TOML、扁平环境变量、APP 环境变量和边界。真实 PG17 契约用批大小 1 和 14 天保留期，检查逐行回收、去重键释放及整月分区的保留边界。
