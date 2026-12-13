# BF-20261205-WEB-156 浏览器矩阵的静态 SDK 核验

完整浏览器矩阵原先核对当前 SDK 的导出及静态 WASM 摘要。WASM 文件相同时，带旧 JavaScript 绑定的源码包仍会进入浏览器调度。替换已生成的浏览器脚本也会进入同样路径。

入口继续检查 WASM，另外校验源码归档摘要，提取归档中的 SDK JavaScript 绑定并与当前受检绑定逐字节比较。实际页面、浏览器脚本与通知 Worker 按发行清单核对。

两个不一致场景均通过受控回归，匹配的夹具仍派发私聊、群聊和附件入口。真实静态包单独完成一致性核验。完整矩阵仍需要包含九项缺失导出的新版 WASM。 [矩阵静态核验](../../openspec/changes/standalone-web-im/evidence/local-web-browser-matrix-static-sdk.json)
