# BF-20261126-37 差量提交后迟到的明文欢迎推送触发重复补拉

原生 SDK 将欢迎消息差量实际写入 SQLite 后，再处理相同 PTS 和 SEQ 的延迟实时包。RED 在处理实时包时再次调用 `updates.getDifference`，测试传输因缺少第二个响应而失败。

SDK 在应用实时包前，根据当前账号 PTS 去掉已经覆盖的 `UpdateNewMessage`。同包其他更新保持原顺序。只有已覆盖消息且没有新 SEQ 的包直接丢弃。序列为零的包不参与 SEQ 连续性检查，仍可推进 PTS。恢复请求附带本地 SEQ。旧差量页中的混合更新继续依据页尾状态推进 PTS。

SQLite 回归从 `pts=1, seq=6` 恢复，差量应用到 `pts=2, seq=7`。迟到的欢迎包只经过一次去重。同包中 PTS 为 3 的新消息仍然写入，后续只有已覆盖消息的包可独立推进 SEQ 到 8。数据库与 SDK 监听器各收到两条不同的消息，网络传输仅请求一次差量。

旧协议的正整数 PTS 达到 `i32::MAX` 后，不同服务端位置可能使用同一个 wire 值。边界回归覆盖该位置的消息继续进入应用器。

```sh
cargo test --locked -p mp-sdk-core --features im --lib \
  should_discard_a_covered_welcome_push_and_apply_the_fresh_update_in_a_mixed_packet
cargo test --locked -p mp-sdk-core --features im --lib \
  test_apply_difference_uses_page_pts_after_mixed_legacy_updates
cargo test --locked -p mp-sdk-core --features im --lib \
  should_keep_messages_at_the_saturated_legacy_pts
```
