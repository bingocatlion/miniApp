# 原生应用会话的受信请求

内核和桥接已有受信请求，Swift 与 Kotlin 宿主还缺少强类型调用。生成合同先复现 `Swift missing func request() throws`。原生会话新增 `RequestClient`，把方法、字节请求体、重复头和可选 OAuth 作用域交给现有内核。

请求沿用签名启动票据的能力、HTTPS 域名及端口约束。SDK 负责 Bearer，原生绑定保留服务端 HTTP 状态和响应字节。请求选项处理在 SDK 执行器上执行，网络失败、关闭票据和解绑沿用内核错误码。 [调用示例](../detailed-design/sdk/bindings.md#swift-和-kotlin-的受信请求)

验收使用本地 PostgreSQL、Redis 和实际 Auth 及分发服务。HTTPS 证书只在验收子进程中信任。验证匿名请求、应用 OAuth Bearer、二进制请求与响应、重复头字段和 307、409 状态，并检查白名单、保留头、无效头值、未批准作用域、离线及解绑行为。 [实库合同](../../crates/mp-server/tests/support/native_account_request.rs)
