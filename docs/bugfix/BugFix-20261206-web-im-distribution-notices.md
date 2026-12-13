# 浏览器矩阵调度前核对静态交付资料

换入另一版的 `TWEB_SOURCES.md` 后，完整 Docker 浏览器矩阵入口仍调度测试。原入口验证页面、脚本、WASM 和源码归档，静态 HTTP 服务还提供部署说明和许可证。

静态服务与矩阵共用九份交付文件的列表。矩阵逐个要求 `SHA256SUMS` 中存在唯一条目，读取对应文件并核对摘要。失败时报告文件名。

公开矩阵命令的夹具提供所需 SDK 导出并替换来源记录，修复前断言未收到预期拒绝，修复后在任何套件调度前返回错误。使用实际独立静态构建另外核对九份文件的 HTTP 响应，覆盖 Rust 许可漏列或重复。 [验收回执](../../openspec/changes/standalone-web-im/evidence/local-web-distribution-notices.json)
