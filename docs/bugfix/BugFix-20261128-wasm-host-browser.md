# BF-20261128-39 macOS Web 宿主链接缺少 `ring` 符号

Web 宿主启用核心签名后，`rust-lld` 报 `ring_core_0_17_14__limbs_mul_add_limb` 和 `ring_core_0_17_14__bn_from_montgomery_in_place` 未定义。构建日志中 Apple `ranlib` 报 WASM 对象不是 Mach-O。生成的 C 归档各只有 96 字节，切换 `AR_wasm32_unknown_unknown` 后仍复用了原产物。

清理 `ring` 的 WASM 构建缓存后，以 LLVM `llvm-ar` 重建。宿主无 IM 测试与旧 IM 浏览器测试各自声明使用的 Cargo feature，`wasm-pack` 可以在构建全部测试目标的准备阶段自动跳过无关目标。

```sh
cargo clean -p ring --target wasm32-unknown-unknown
AR_wasm32_unknown_unknown=llvm-ar wasm-pack test --headless --chrome \
  sdk/bindings-wasm --no-default-features --features host --test host_bridge_test
```

Chrome 的 Wire2 集成夹具通过本地 HTTP 转发实际 OAuth `authorize`、`token` 和 IM 凭据入口。缺少 `authorize` 时，应用 IM 首次连接返回网络错误 1000。宿主设备签名仍由 Chromium Web Crypto 完成，测试只记录签名数和事件包数。
