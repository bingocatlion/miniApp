# 全 feature 严格 Clippy 暴露适配器告警

- 日期 2026-11-24
- 发现于 f4 任务 13.3
- 影响 `mp-server` 可选适配器和 Rust CI

## 现象

在 Rust 1.96 上开启所有 feature，首轮严格检查在库编译阶段报告 69 条诊断。默认 feature 的 Clippy 作业没有检查 Scylla、两种搜索引擎、消息总线、Redis 和分析组合。

## 修复

清理可选模块内未使用的私有辅助代码和导入，保留排序方向、错误转换和消息投递默认值。ClickHouse 延迟初始化状态放在单独的堆分配中。消息队列统计仍用 `u64::MAX` 初始化最小耗时，避免第一条样本被错误记录为 0。`DeliveryGuarantee` 的命名 lint 例外限定在枚举上，以兼容公开 Rust 名称和线上序列化值。

## 防回归

本地 `cargo check --locked -p mp-server --all-features --all-targets` 和 `cargo clippy --locked -p mp-server --all-features -- -D warnings` 均通过。`test-features (all)` 执行相同命令。
