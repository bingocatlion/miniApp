# BF-20261126-51 SDK 拒绝带合并 SEQ 条目的 Wire2 差量

RED 通过真实 Noise 握手，返回一条合并后的状态条目和同页消息。SDK 返回 `envelope v2 difference is outside the supported plain-message page contract`，页内消息也无法补回。

服务端只保留各实体键最新的 `StateEntry`，因此 SEQ 差量允许中间位置被覆盖。SDK 检查条目严格升序、位于请求与页尾之间，并校验实体键、版本和墓碑格式。原生 SQLite、redb 和 WASM SQLite 按认证设备记录完整条目，较早 SEQ 无法覆盖更新的记录。新条目、同页消息以及全宽游标共用存储批次。

SQLite v6 迁移保存实体键和 canonical protobuf。WASM 编码 4 同时保存消息与条目，支持读回编码 1–3。测试覆盖同页内联数据、指针、墓碑、不同设备范围，以及游标或快照落盘失败后重试。

```sh
cargo test --locked -p mp-sdk-core --features im --test wire2_envelope_sync
```
