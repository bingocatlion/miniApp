# 并行单元测试中 tracing 捕获偶发收不到事件

- 日期：2026-11-02
- 影响模块：`crates/mp-server/src/messaging/legacy_secret_chat_handlers.rs` 测试 `secret_chat_events_stay_low_cardinality`（im feature）
- 发现于：agent-base 迁移收尾，im 严格全量

## 现象

全量 lib 单元测试中偶发失败，断言 `secret_chat.requested` 事件未被捕获。单独运行、只跑本模块、`--test-threads=1` 都通过。

## 根因

- 五个事件都走同一个 `info!` callsite。tracing 的 callsite interest 缓存是进程全局的。
- 并行的其他测试可能先命中这个 callsite，当时本测试的捕获 subscriber 还没安装，或者 callsite 正在注册。这样缓存的 interest 不包含本测试的 subscriber，事件就不会分发给它。

## 修复

在 `with_default` 的闭包开头调用 `tracing::callsite::rebuild_interest_cache()`，以当前已安装的 subscriber 重新计算缓存。

## 防回归

- 修复后全量 lib 连续 10 次通过，im 严格全量 5594 通过、0 失败。
- 经验：用 scoped subscriber 捕获事件、并且与其他测试并行运行的单元测试，安装 subscriber 后先 `rebuild_interest_cache()` 再触发事件。
