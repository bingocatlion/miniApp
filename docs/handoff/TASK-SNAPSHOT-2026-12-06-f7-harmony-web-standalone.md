# F7 12.1 Harmony 与 Web 私聊独立部署联调

两个宿主账号通过 `AppSession.im()` 获取独立 Auth 签发的 Wire2 凭据。Chrome 通过实际 Dimina 界面发送和读取消息，Harmony 演示控制器在 macOS Node 下使用真实 N-API 和 Rust SDK。两端经同一 `mp-im-gateway` 在线互发两条。切断 Harmony TLS 连接后，Chrome 发送五条。Harmony 重连后按序收齐，并在历史查询中读到同一批消息。两端关闭绑定，PostgreSQL 保存连续会话位置 1–7，网关记录九次 WebSocket 投递入队。 [验收回执](../gates/evidence/f7-local-harmony-web-standalone-20261206/receipt.json)

Chrome 首次收到消息时，界面行缺少可读取的会话序号。浏览器合同因此失败。补充 `data-conv-seq` 后，合同从可见消息行读取 SDK 序号，且与服务端日志和数据库记录一致。 [本机复验命令](../../examples/host-demo/harmony/README.md#本机合同)

双 Chrome 界面、双 Harmony 本机控制器及其通知引用回归均通过。Web 宿主服务的三个测试通过。测试结束后回收一次性 Docker 容器。

F7 12.1 与 F6 12.1 继续跟踪 Harmony NEXT 的签名 HAP、ArkUI 界面、物理双设备与四端分发验收。本轮使用本机 Docker、独立服务和 Chrome，独立 Web IM 客户端的群聊、图片与文件收发在其单独的 OpenSpec 变更验收。 [F7 任务](../../openspec/changes/f7-host-integration-harmony/tasks.md) [F6 任务](../../openspec/changes/f6-sdk-core-and-bindings/tasks.md)
