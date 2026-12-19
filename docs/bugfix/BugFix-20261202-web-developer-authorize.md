# Web Worker 开发者授权

签名的 Rust 宿主合同先复现 `MPAuth.authorize` 返回 9012 `not_implemented`。启动票据未批准的 scope 应返回完整的 3412 错误信封。

桥现在从实际启动票据解析绑定账户和规范应用 ID。SDK 为每次开发者授权生成独立 PKCE，验证 issuer 的同意内容和实际签发范围，限制回传为授权码、verifier、范围与 TTL。Web 的默认同意弹层位于受信宿主页面，用户可以逐项选择。票据关闭、绑定结束或请求取消会触发宿主取消信号。

本机 Chrome 用真实 Dimina Worker 及新生成的 WASM 发起授权。启动和设备绑定使用签名回环夹具，授权、同意和兑换请求使用运行中的正式 Auth 路由、受限 PostgreSQL 17 连接和 Redis。拒绝返回标准 9003，Auth 校验未登记 scope 返回 3412。批准后 Worker 的授权码与 S256 verifier 可通过机密客户端兑换，数据库核对只有一次发码及一条访问令牌。 [F7 验收回执](../gates/evidence/f7-local-web-developer-authorization/receipt.json)
