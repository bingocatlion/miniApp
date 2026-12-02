# Harmony NAPI 异步设备签名

清单令牌轮换进入 `device.sign` 后，宿主返回 Promise。实际 NAPI 加载旧实现时，启动以 1001 失败，分发服务未收到轮换请求。

NAPI 为返回的 Promise 登记兑现与拒绝处理器，让 ArkTS 线程继续运行。只有原有的 Rust 阻塞工作线程等待结果。处理器持有对待完成请求的弱引用，使超时、环境退出或实例关闭后到达的结果失效。已有同步 Port 继续走原有返回格式。

本机 Node NAPI 和真实 Rust SDK 完成 Ed25519 清单轮换验签，异步拒绝保留 9020。TypeScript 编译的 SDK 包装通过同一联调，两个 OHOS 目标成功链接。Harmony 系统密钥和 ArkTS 应用仍需运行验收。 [验收回执](../gates/evidence/f7-local-harmony-async-port-fa5c74fb/receipt.json)
