# BF-20261126-38 SDK 无法读取超过 32 位的账号同步位置

在现有 SQLite 表写入 `pts=2147483654` 后重开 SDK，`get_updates_state` 报 `Integer 2147483654 out of range at index 0`。数据库保存的是有符号 64 位整数，SDK 的读取类型和恢复状态仍是 `i32`。在改变读取类型后，旧 redb 记录用新布局解码出现 `unexpected end of file`。

账号同步位置以 `i64` 从各存储恢复。原生 SQLite 继续使用既有整数列，redb 识别原来包含一个 `i64` 和四个 `i32` 的 bincode 记录。WASM SQLite 为快照行记录编码版本，同一行原子保存版本和内容。旧编码中的位置无损扩大，缓存中的其他数据随快照读取。旧版差量请求按原 protobuf 字段定义转换位置，字段 7 `seq` 保留完整的 64 位值。

原生回归使用 32 位以上的 PTS 和日期、超过 JavaScript 安全整数范围的 QTS，以及接近 `i64::MAX` 的 SEQ。测试覆盖重启读取、物理存储中不同宿主的隔离、实际 `UpdatesSyncManager` 初始化和旧请求投影。

WASM 回归在 Node 的 WASM 运行器中打开原始快照表。旧表读出的频道位置为 77，写入四个宽位置并重新打开后，既能读取完整精度，也能读取原频道位置。macOS 构建该用例时，C 依赖归档使用 LLVM 的 `llvm-ar` 和 `llvm-ranlib`。

```sh
cargo test --locked -p mp-sdk-core --features im --lib should_restore_full_width_account_positions_when_reopening_sqlite
cargo test --locked -p mp-sdk-core --features im --lib should_keep_full_width_positions_when_initializing_the_sync_manager
cargo test --locked -p mp-sdk-core --features im --lib should_upgrade_a_legacy_redb_cursor_when_saving_full_width_positions
CARGO_TARGET_WASM32_UNKNOWN_UNKNOWN_RUNNER=wasm-bindgen-test-runner \
  cargo test --locked -p mp-sdk-core --test wasm_account_sync_cursor \
  --target wasm32-unknown-unknown --no-default-features --features im,sqlite,js
```
