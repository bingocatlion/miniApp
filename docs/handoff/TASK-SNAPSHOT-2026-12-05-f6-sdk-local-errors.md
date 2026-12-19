# F6 5.3 SDK 本地错误与三语词条

SDK 的 16 个本地错误由同一份规格表生成 Rust 和 TypeScript 目录。中文、英文和日文共 48 条文案来自共享词条源，生成器会拒绝缺词、空词条和未登记的键。Rust 宿主通过 `SdkError::local_error()` 读取目录，Web 与控制台 SDK 使用同一组键和恢复类别。 [接入说明](../detailed-design/sdk/mp-sdk-core.md#9-错误类型与-error-codesmd-映射)

逐码用例覆盖代码、本地化键与重试分类。运行时回归补充了实际失败路径。旧代次 Store 写入在重新绑定后返回 `9022`，损坏的本地数据库返回 `9020`，缺少媒体处理能力时任务查询返回 `9016`，开发者 HTTP 超时返回 `9002`。IM `3801` 拒绝事件按请求所属的启动票据投递，仍可核对溢出与恢复。 [回归记录](../bugfix/BugFix-20261205-sdk-local-error-catalog.md)

启用 IM 和 P2P 的 Rust 库与六个本机集成目标共通过 1,047 项，另有 6 项既有忽略。原生 Release 的 `9030` 测试通过。Chrome 中的 WASM Host 合同通过 2 项，关闭后的 `9010` 携带本地化键和 R0。控制台通过 225 项，Web 词条相关测试通过 15 项，契约生成器通过 59 项。控制台发布入口和压缩体积检查均通过。

```sh
node --test scripts/contract/*.test.mjs
node scripts/gen-sdk.mjs --check
cargo test --locked -p mp-sdk-core --features im,p2p --lib \
  --test bridge_fixtures --test file_transfer_queue_test --test integration_test \
  --test media_composition_api_test --test platform_device_session --test platform_foundation
cargo test --locked --release -p mp-sdk-c-abi-core --lib \
  ports::tests::should_return_9030_when_sync_wait_on_main_thread -- --exact
```

Rust 与 UniFFI 的通用错误类型统一继续由 F6 5.1 跟踪。 [OpenSpec 清单](../../openspec/changes/f6-sdk-core-and-bindings/tasks.md)
