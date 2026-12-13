# BF-20261205-WEB-143 原生验收入口的异步运行时

## 现象

`node scripts/ci/sdk-static.mjs` 报告 `group_operations_native.rs`、`private_reply_native.rs` 和 `group_operations_storage.rs` 有显式 `block_on` 调用，使 SDK 静态检查失败。

## 修复

- 普通群和私聊回复探针复用仓库现有的 Tokio 单线程入口模式。输入大小上限、请求截止时间、错误退出和公开回执格式保持一致。
- 群操作测试把真实 SQLite 的阻塞池限制为一个线程，在独立的 Tokio 异步入口驱动请求。占用存储线程时切换账号，继续断言传输调用数为零、调用返回认证错误、原操作仍在等候。

## 回归

```sh
node scripts/ci/sdk-static.mjs
node --test scripts/ci/static-checks.test.mjs sdk/scripts/toolchain-env.test.mjs sdk/scripts/build-wasm-packaging.test.mjs
cargo test --offline --locked -p mp-sdk-core --features im,im-group,client-storage-sqlite --test group_operations_storage
cargo build --offline --locked -p mp-sdk-core --features im,im-group,client-storage-sqlite,client-storage-redb --example group_operations_native --example private_reply_native
```

SDK 静态检查及七项脚本回归通过，真实 SQLite 群操作合同通过 20 项。两份探针重新编译后各验证畸形与超长输入，均以状态码 1 结束，标准输出为空。用真实 Auth 和 Wire2 复验三账号建群确认丢失后的单群重放，以及原生私聊发件箱发送回复后的 Chromium 接收、原文跳转与真实已读。验收后隔离数据库和认证角色均为零。 [验收回执](../../openspec/changes/standalone-web-im/evidence/local-web-async-native-probes.json)
