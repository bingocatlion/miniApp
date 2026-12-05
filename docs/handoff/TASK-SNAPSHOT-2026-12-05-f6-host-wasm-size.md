# F6 Web 宿主 WASM 体积门禁

默认 Web 宿主的 Linux CI 从锁定的 workspace 构建 `host,js,single-threaded`，生成浏览器产物并优化 WASM。WASM 与 JS 加载器的 gzip 合计上限为 2,097,152 字节。

本机 7 项门禁测试通过。本机既有浏览器包的 WASM gzip 为 1,598,004 字节，加载器为 11,524 字节，合计 1,609,528 字节。该实测来自此前构建的浏览器包。新接入的 CI 作业运行、Android 和 iOS 体积、feature 增量及全端聚合报告仍待验。

[配置与复验命令](../bugfix/BugFix-20261205-host-wasm-size.md)
