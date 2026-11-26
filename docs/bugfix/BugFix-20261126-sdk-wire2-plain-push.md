# BF-20261126-46 Wire2 v2 文本私聊 PUSH 未落库

真实 Noise 握手选择 `im.envelope.v2` 后，测试对端下发 `UpdateMessage(StoredMessage)`。RED 等待 3 秒仍未收到 `SdkUpdate::NewMessage`，该信封仅到达旧协议分发。

运行时按接收时的宿主应用、账号和设备投递给 `UpdatesSyncManager`。SDK 校验文本私聊成员、消息键及连续 PTS，并在一个存储批次应用消息、会话、历史缺口和设备游标。会话消息编号用 `conv_seq` 的 64 位原值。提交后才发事件。SQLite 拒绝游标更新时整包回滚，SDK 使用上次提交的位置补拉。实际服务端的旧版欢迎消息仍由原投递契约处理。v2 生产者、信封差量和队列确认继续由 F5 跟踪。

```sh
cargo test --locked -p mp-sdk-core --features im --test wire2_envelope_sync
```
