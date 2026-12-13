# BF-20261206-WEB-249 候选 SDK 预检核对 JavaScript 与 WASM 初始化

候选 SDK 和完整 Docker 矩阵原先核对 JavaScript 方法与 WASM 的同名函数。两个文件即使拥有完整名称，也可能因为 WASM 依赖了当前 JavaScript 未提供的导入函数而不能初始化。

两个入口现在向生成包的默认网页初始化函数传入已检查的本地二进制，并核对返回的实际函数。缺失导入时保留链接错误的诊断，矩阵在调度之前退出。

回归先复现名称齐全而缺少导入的夹具能够通过两个入口。修复后，同一夹具均被拒绝。另对现有 WASM 的内存副本修改一个导入名并保留所有导出，复核拒绝；原始冻结包的 11 项私聊入口实际完成初始化。 [预检回执](../../openspec/changes/standalone-web-im/evidence/local-web-sdk-link-preflight.json)
