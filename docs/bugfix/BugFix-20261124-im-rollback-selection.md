# BF-20261124-06 · IM 回退版本选择

核心和 IM 共用 Diesel 版本表。新核心迁移的日期晚于 IM 基线。测试用整个集合的 `revert_last_migration` 回退了核心 0020，所以 `ab_im` 回退断言失败。

夹具从实际 IM migration source 读取版本，按版本逆序执行 IM 的 down，再核对 `ab_im` 已删除、核心表和数据仍在。生产迁移执行顺序保持独立的全链验收。PG17 中 IM feature 常规与实库共 33 例通过。
