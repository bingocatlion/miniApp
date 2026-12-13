# BF-20261205-WEB-169 静态入口未限制浏览器连接来源

原先会话深链接可取得静态应用入口，但响应缺少部署设计要求的内容安全策略。定向用例读取该响应头时得到空值。

会话入口和 Push Worker 现在使用同一策略。页面保留同源请求、配置的 Wire2 网关、附件直传来源以及同源 WASM 加载。两个浏览器已核对实际 SDK 加载和不同端口的连接隔离。部署示例随静态包提供。 [静态策略验收](../../openspec/changes/standalone-web-im/evidence/local-web-static-connect-policy.json)
