# BF-20261205-WEB-162 浏览器矩阵加载清单之外的资产

静态目录合并两次构建后可能留下旧脚本。原预检只核对清单已列出的文件。受控回归把 `index.html` 改为引用未列出的脚本并更新了页面摘要，原矩阵仍然调度了场景。

矩阵与验收 HTTP 服务器共用相同的资产路径规则。预检要求可提供的脚本、样式和 WASM 都在清单内，并核对内容摘要。回归验证未列资产在调度前被拒绝，当前实际静态包通过核验。 [静态资产核验回执](../../openspec/changes/standalone-web-im/evidence/local-web-browser-matrix-asset-inventory.json)
