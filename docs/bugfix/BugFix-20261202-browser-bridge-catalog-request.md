# 浏览器桥目录的受信请求夹具

Chrome 运行含 IM 的 WASM 时，原有成功样本向不在启动票据许可清单的域名发请求。真实 Dimina worker 返回 3416，目录验收在期待 200 的断言处停止。

夹具通过回环 HTTPS 服务验证成功样本。票据仅批准该服务的主机名与端口，并通过本地 OAuth 夹具签发 `openid`。HTTPS 服务核对最终收到的 Bearer。另一个端口继续验证 3416，授权订阅也检查首条快照之后的 scope 更新。

编入 IM 的 WASM 同时启用了群组和存储。目录分别核对编译能力、票据能力和实际实现。只有构建及票据都批准存储时，就绪流才返回 `store: ready`。

Chrome 的三个浏览器合同通过，覆盖 81 个事件路由。另有 13 个 Web 宿主测试、23 个小程序 JS 测试和 6 个目录校验与生成测试通过。 [本机回执](../gates/evidence/f7-local-web-bridge-catalog-7942b96e/receipt.json)
