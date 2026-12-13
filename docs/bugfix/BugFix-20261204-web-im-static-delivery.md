# BF-20261204-WEB-99 静态交付说明和逐文件校验

独立静态目录原先没有部署说明、tweb 来源表或逐文件摘要。发布时只核对 HTML 与 WASM 可能遗漏混入其他版本的 JavaScript 或 CSS。

构建输出部署文档和上游来源表，在文件写出后生成 `SHA256SUMS`。可对原目录运行标准校验命令，也可从同源静态服务读取清单并核对实际响应。完整目录切换与回退沿用现有 Auth、Wire2 与消息数据。

分发回归先观察到缺少清单，再验证标准格式和静态读取。只改变脚本而保留 HTML 与 WASM 时，能够查到不匹配的文件。 [静态交付回执](../../openspec/changes/standalone-web-im/evidence/local-web-static-delivery.json)
