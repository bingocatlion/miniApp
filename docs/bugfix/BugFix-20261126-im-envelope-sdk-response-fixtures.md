# BF-20261126-23 信封同步响应扩展后的 SDK 测试构造

信封 v2 为首次同步和差量响应增加可选 `sync_state`。Rust 生成类型包含该字段，SDK core 和 WASM 中的旧协议测试使用完整结构体字面量。

- `cargo check --locked -p mp-sdk-core --features im --tests` 实际报出 18 个 E0063。协议包和服务端的单包测试范围没有编译这些 SDK 构造。
- SDK 旧响应夹具使用 `..Default::default()` 保留原有 `result`，可选位置字段为空。原生 core 和 WASM 均从同一份 `mp-im-protocol` 生成类型构建。
- 编译恢复后，SDK 同步 317 项及另行运行的 2 项性能用例通过。WASM `im` 测试目标完成编译。

同步响应扩展后，验证 SDK 的原生 `im` 测试目标及 WASM `im` 构建。

```sh
cargo test --locked -p mp-sdk-core --features im --lib im::sync::
cargo check --locked -p mp-sdk-wasm --target wasm32-unknown-unknown --features im --tests
```
