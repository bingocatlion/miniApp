# 冻结 WASM 的 Rust 许可随包交付

独立 Web IM 的静态包只有预编译 SDK 随附的许可证，测试无法读取已核对版本的 Rust 依赖许可。新增分发测试复现静态文件和源码压缩包都缺少该清单。

- 通过二进制中的编译器记录和 crate 版本路径识别冻结产物，并复核基线 Cargo 依赖图。按锁定散列读取 `.crate` 归档的许可原文，另记录四份缺失原文的上游来源。
- 静态包附带 Rust 许可清单及工具链版权压缩文件。构建核对实际输出的 WASM 和版权压缩文件的 SHA-256，并把新文件加入静态校验与源码包。
- 完整 Rust 对应源码仍待确认。`mp-im-protocol` 在仓库内标注的 `AB-P0-13` 权利确认仍待完成。 [验收回执](../../openspec/changes/standalone-web-im/evidence/local-web-frozen-wasm-rust-notices.json)

- 2026-12-05 已补齐生成时的 Cargo 环境变量。恢复的本地候选补丁可从干净基线重放，离线依赖解析和历史摘要核对通过。候选仍待实际生成 WASM 并比对。 [源码恢复回执](../../openspec/changes/standalone-web-im/evidence/local-web-frozen-wasm-source-recovery.json)
