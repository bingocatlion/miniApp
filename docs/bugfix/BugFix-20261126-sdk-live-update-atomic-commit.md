# BF-20261126-41 实时推送写游标失败后仍留下消息

原生 SQLite 在 SDK 处理两条消息的推送时拒绝写入 `pts=3`。RED 在 `!storage.message_exists(1, 8801, 601)` 失败，说明游标写失败后首条消息已经入库。

`UpdatesSyncManager::handle_updates` 的普通推送路径收集批内事件。消息、会话、历史缺口等本地效果与页尾游标共同提交，随后更新运行态并按包顺序通知。SQLite、redb 和 WASM 使用已经接入的存储事务接口。带旧 QTS 更新的包经过逐条写入与确认流程。

SQLite 回归在失败后确认 PTS 仍为 1，消息、会话和通知均未出现，历史缺口也保留。解除故障后重放该包两次，验证消息 601、602 各通知一次，PTS 前进到 3，SEQ 保留为 6，且没有额外差量请求。redb 的短消息路径验证会话读失败时回滚。WASM SQLite 的短消息路径验证拒绝快照后磁盘和运行态都保持原位置，并重开验证重试结果。

```sh
cargo test --locked -p mp-sdk-core --features im --lib should_rollback_a_live_packet_when_its_cursor_cannot_be_saved
cargo test --locked -p mp-sdk-core --features im --lib should_rollback_a_redb_live_packet_when_its_dialog_cannot_be_read
CARGO_TARGET_WASM32_UNKNOWN_UNKNOWN_RUNNER=wasm-bindgen-test-runner \
  cargo test --locked -p mp-sdk-core --test wasm_account_sync_cursor \
  --target wasm32-unknown-unknown --no-default-features --features im,sqlite,js
```
