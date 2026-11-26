# BF-20261126-56 SDK 拦截 Wire2 清空全部置顶

RED 用例在已协商 `im.envelope.v2` 的传输上调用默认文件夹的强制空顺序。SDK 返回 `messages.reorderPinnedDialogs order cannot be empty`，请求停在客户端。

Rust 入口按当前传输协商结果放行 `force=true`、`folder_id=0` 的空顺序。WASM 使用同一能力判断，其他空顺序沿用输入校验。SDK 契约验证成功时只发送一次原 RPC，拒绝时没有请求。

实际 Wire2 联合用例使用公开的 `AccountSession` 清空默认文件夹的规范私聊置顶。PG17 保存两个空置顶值和空的文件夹顺序，随后 SDK 从差量读取新 SEQ。

```sh
cargo test --locked -p mp-sdk-core --features im --lib --test wire2_envelope_sync
cargo test --locked -p mp-server --features im --test im_send_atomic_postgres_test -- --test-threads=1
cargo check --locked -p mp-sdk-wasm --target wasm32-unknown-unknown --features sqlite
```
