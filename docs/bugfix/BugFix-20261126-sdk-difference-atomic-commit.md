# BF-20261126-39 游标写入失败后差量消息已入库

从 PTS 1 拉取含欢迎消息的差量页。原生 SQLite 触发器拒绝 PTS 2，SDK 返回写入错误，但回归断言 `!storage.message_exists(1, 8801, 601)` 失败。WASM SQLite 拒绝包含 PTS 2 的快照后，内存游标已经是 2，磁盘游标仍是 1。

差量应用器通过 `UpdatesStorage::try_commit_batch` 将页面数据与页尾账号游标一起提交。原生 SQLite 持有写事务，页面里的局部写入使用保存点。WASM 在私有快照上应用页面，单次保存后再发布内存状态。`UpdatesSyncManager` 在批提交成功后更新运行态并发出页面事件。

原生回归验证失败后消息和会话均不可见，历史缺口保持原值，监听器无通知。解除故障后，两次差量请求参数完全一致，消息、会话未读数、关闭的缺口和新 PTS 一起出现。WASM 回归重新打开实际 SQLite 快照验证失败与重试两个结果。redb 批提交、实时推送的事务接线及 v2 设备确认继续由 9.5 跟踪。

```sh
cargo test --locked -p mp-sdk-core --features im --lib \
  should_rollback_a_plain_difference_when_its_cursor_cannot_be_saved
CARGO_TARGET_WASM32_UNKNOWN_UNKNOWN_RUNNER=wasm-bindgen-test-runner \
  cargo test --locked -p mp-sdk-core --test wasm_account_sync_cursor \
  --target wasm32-unknown-unknown --no-default-features --features im,sqlite,js
```
