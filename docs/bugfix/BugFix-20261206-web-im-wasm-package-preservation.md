# WASM 打包失败时保留当前五种产物

原构建入口直接写入 `pkg-web` 等发布目录。隔离夹具在最后一个包写出空二进制后触发发布检查失败，发现原有的 `pkg-web` 已被候选覆盖。

构建现在在同一文件系统内生成候选包，校验公开声明、README 与大小，通过后才逐个移动到现用路径。替换失败或收到可处理的终止信号时恢复旧目录。如果文件系统阻止恢复，保留暂存目录及备份并上报路径。完整打包使用排他锁。

回归由本地工具链夹具生成候选文件，验证生成失败、检查失败、替换失败、中断和已有锁等路径。冻结 SDK 的 WASM 和 JavaScript 绑定以 SHA-256 复核。 [WASM 打包回执](../../openspec/changes/standalone-web-im/evidence/local-web-wasm-package-preservation.json)
