# BF-20261126-44 Wire2 设备游标串用

同一宿主的两台设备使用同一个 SQLite 数据库。在第一台设备提交普通明文页后，第二台设备完成 Noise 握手。RED 中第二台设备发送了第一台设备的 QTS `9007199254740993`，它应从自己的基线 `9007199254741183` 开始。

`EnvelopeSyncScope` 使用宿主应用 ID 和 Wire2 SESSION 认证后的账号、设备引用。SQLite v005 增加三列主键的 `envelope_sync_state` 表，redb 增加独立的设备游标表，WASM SQLite 增加快照编码 3 并兼容读取编码 1 和 2。原应用级记录继续服务旧版路径。普通明文差量页及其范围游标通过同一个 `UpdatesStorage::try_commit_batch` 写入。

第二项 RED 使用同设备的新授权模拟服务端返回 `428 SYNC_BASELINE_REQUIRED`。SDK 调用 `getState` 建立新授权的基线，再用原已提交的位置重试一次。该步骤在服务端位置较高时仍能拉取缺失消息。

预认证客户端调用 `SdkApi::trigger_updates_sync_once` 时，同步管理器先准备当前会话的游标。回归覆盖调用前没有执行单独的登录初始化，并校验第一条差量请求和明文消息落库。

```sh
cargo test --locked -p mp-sdk-core --features im --test wire2_envelope_sync
cargo test --locked -p mp-sdk-core --features im --lib should_reopen_separate_envelope_cursors_for_each_account_and_device
cargo test --locked -p mp-sdk-core --target wasm32-unknown-unknown --no-default-features --features im,sqlite,js --test wasm_account_sync_cursor
```
