# BF-20261124-07 · 无默认 feature 构建仍引用 worker 指标

8.1 的 `cargo check --workspace --no-default-features` 返回 E0433。监控模块直接引用了仅在 `diesel-backend` 下编译的 `worker` 模块。先前的 diesel-only 编译组合启用了这个 feature，因此没有复现错误。

指标采集调用采用和模块相同的 feature 条件。无默认 feature 的构建通过 `cargo check -p mp-server --no-default-features` 验证。默认 feature 继续用 `metrics_catalog_test` 验证 worker 租约、tick 错误和 outbox 指标。

Workspace 作业仍依赖 f6 的无 IM SDK 构建。FFI 与 WASM 在主干已有显式 `compile_error!`，对应 f6 第 4 组和第 7 组。
