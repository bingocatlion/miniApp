# F6 2.2 Open 文件 HTTP 路由和幂等

Open HTTP 面挂载 `POST /v1/open/files:presign` 与 `POST /v1/open/files/{file}:complete`。使用已验证的 OAuth 签发方和主体决定访问范围。对于配置签名传输的本地存储或代理 S3，Open 角色可同时挂载签名 PUT 路径。 [服务端详细设计 §14.1](../detailed-design/services/mp-server.md)

HTTP 幂等复用 `mp_platform.idempotency_key`。顺序重试先验证当前授权，再返回已提交回执。并发请求以事务锁序列化同一请求键的最终写入。预签名会话和回执一并提交，失败或落败请求取消多余的对象上传。完成回执和文件发布、两级计量、通知一并提交。同键改写请求返回 3900，签名回执使用 `no-store`。

本机回归从未挂载路由的 404 开始，验证实际 Open 路由、中间件、签名 PUT、并发预签名、并发完成、变更请求冲突、撤回授权后拒绝重放，以及重复请求只发布和计量一次。Open 文件、上传会话与平台幂等共通过 38 项测试。服务二进制的 `routes --json` 已列出两个 Open 文件方法。

F6 2.2 继续跟踪非 IM 持久上传队列。需让本地任务重开和断点恢复使用实际 Open 路由，并核对签名过期后的会话续传行为。 [OpenSpec 清单](../../openspec/changes/f6-sdk-core-and-bindings/tasks.md)
