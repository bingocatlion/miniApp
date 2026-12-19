# F7 4.7 本机内存安全验证

2026-12-02 在 macOS arm64 对 `c6246677` 运行 C ABI 和 NAPI 宿主测试。Rust 以 `nightly-2026-12-01` 重建标准库并启用 AddressSanitizer。C++ 通过 `MP_ASAN=ON` 链接 Rust 的稳定 ASan 运行时。C ABI 模拟内核 51 项、Harmony 真实内核 3 项、NAPI C++ 核心和跨 ABI 集成 19 项均通过，没有 ASan 报告。

```sh
export RUSTFLAGS=-Zsanitizer=address
export ASAN_OPTIONS=halt_on_error=1:detect_stack_use_after_return=1
cargo +nightly-2026-12-01 test --locked -Zbuild-std --target aarch64-apple-darwin -p mp-sdk-c-abi-core
cargo +nightly-2026-12-01 test --locked -Zbuild-std --target aarch64-apple-darwin \
  -p mp-sdk-harmony --no-default-features --features real-kernel
```

macOS `leaks --noContent --atExit` 先检出故意保留的分配，再分别运行同版本的 4 个 Rust 测试进程和 2 个 C++ 测试进程，均报告 0 次泄漏、0 字节。C++ 构建使用 [NAPI 宿主 CMake 入口](../../sdk/bindings-harmony/napi/CMakeLists.txt)。 [验收回执](../gates/evidence/f7-local-harmony-sanitizers-c6246677/receipt.json)

F7 4.7 完成。Harmony 设备及模拟器上的 NAPI 加载继续由 4.8 验收。
