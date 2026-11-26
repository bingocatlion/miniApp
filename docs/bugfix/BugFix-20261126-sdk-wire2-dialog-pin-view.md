# BF-20261126-54 Wire2 置顶未显示在本地会话

实际 Noise 下发 `dialog:dm:3301:8801:pinned` 后，RED 查到已提交的 SEQ 和条目。分页首项仍是会话 4402 及顺序 0，预期会话 3301 及顺序 4。接通本地读取后的第二个 RED 等待三秒仍收不到 `DialogUpdated`。

会话详情和分页在当前 Wire2 账号及设备范围内读取 `DialogPinnedState`。私聊对端来自键中的两个数字协议用户 ID。列表在切页前应用顺序，回调在同一批次中取得最终会话视图。未协商 v2 的调用继续读取旧会话表。

SQLite 和 redb 使用相同的 Noise 场景。其他账号或设备的置顶条目及不属于当前用户的私聊键均由场景覆盖。差量以空字节内联值取消置顶，与实时置顶分别在本地 SEQ 提交后发出会话事件。

```sh
cargo test --locked -p mp-sdk-core --features im --lib --test wire2_envelope_sync
AR_wasm32_unknown_unknown=llvm-ar CARGO_TARGET_WASM32_UNKNOWN_UNKNOWN_RUNNER=wasm-bindgen-test-runner \
  cargo test --locked -p mp-sdk-core --test wasm_account_sync_cursor \
  --target wasm32-unknown-unknown --no-default-features --features im,sqlite,js
cargo check --locked -p mp-sdk-wasm --target wasm32-unknown-unknown --features sqlite
```
