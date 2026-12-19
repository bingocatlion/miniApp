# F7 Web 清单令牌轮换

2026-12-02 本机 Chrome 通过 BR-11。分发服务使用正式设备登记、启动检查、清单轮换和清单接口，持久化使用隔离 PostgreSQL 17.12 的服务角色。

测试将本次登记令牌的库内期限及返回期限同时调到六天后。首次轮换返回临时失败，保留 SDK 实际发出的旧清单 URL。第二次由 SDK 生成设备签名，服务签发新令牌。Dimina 两次均收到启动参数。独立 HTTP 上下文轮换后回读两个 URL，均获 200，`mt`、`lang` 与发布版本、包摘要符合合同。

[复验方式](../../examples/host-demo/web/README.md#清单令牌轮换验收) · [本机回执](../gates/evidence/f7-local-web-manifest-rotation-b9817d44/receipt.json) · [F7 任务](../../openspec/changes/f7-host-integration-harmony/tasks.md)

F7 11.4 的 iOS 路径待验收。

## Chrome E-HOST-02

同一真实分发环境先通过 SDK 启动已上架示例。夹具在隔离 PostgreSQL 标记下架，缓存到期后由服务端返回 `delisted/keep`。首次拒绝和切断分发后重试均显示 9018，没有新视图或清单请求。BR-11 与 E-HOST-02 两项 Chrome 运行时用例通过。 [下架回执](../gates/evidence/f7-local-web-delisted-offline/receipt.json)

F7 11.3 的三端原生路径待验收。
