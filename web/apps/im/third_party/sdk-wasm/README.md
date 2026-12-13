# 冻结 WASM 的 Rust 许可和来源

`RUST_LICENSES.json` 按冻结 SDK 的 SHA-256 记录最后一次生成命令、Cargo 环境变量、二进制 `producers` 区段中的工具版本，以及对应的 crate 许可证。静态构建使用这一摘要核验实际输出的 WASM。`RUST-COPYRIGHT.html.gz` 保存 Rust 1.96.0 工具链随附的 `share/doc/rust/COPYRIGHT.html`，清单记录压缩文件及 HTML 原文各自的 SHA-256。

依赖图以清单指定的基线提交和 `Cargo.lock` 为输入。以下命令只解析依赖，不构建 WASM。

```sh
cargo tree --manifest-path sdk/bindings-wasm/Cargo.toml --locked --offline \
  --target wasm32-unknown-unknown --no-default-features \
  --features im,indexeddb,js,client-storage-indexeddb \
  --edges normal,no-proc-macro --prefix none --format '{p}'
```

`binarySourcePath: true` 表示 WASM 中有该 crate 和版本的源码路径。清单的其余条目来自这份依赖图。注册表条目按 `Cargo.lock` 的 SHA-256 核对完整 `.crate` 文件，再提取许可证和版权文件。文件内容按自身 SHA-256 存于 `texts`，重复正文只保留一份。

三份缺少正文的 crate 归档，分别按 `.cargo_vcs_info.json` 的提交补齐 gloo-timers、prost、prost-reflect。pharos 0.5.3 的发布 README 指向 Unlicense，清单保存其 SPDX 对应文本和来源。各原文入口记录在清单内。

本地候选补丁从历史基线重放生成前的四个 Rust 文件。离线解析得到同一组 169 个注册表依赖和 6 个本地 crate。候选源码仍需按生成命令重建并比对二进制，`crates/mp-im-protocol/Cargo.toml` 记录的 `AB-P0-13` 仍等待权利确认。 [恢复回执](../../../../../openspec/changes/standalone-web-im/evidence/local-web-frozen-wasm-source-recovery.json)
