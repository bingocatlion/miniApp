# F7 Web 发布启动与事件入库

2026-12-02 补齐共享 `MPUpdate.track` 和 `flush`。容器按票据绑定的应用和版本持久入队，签名请求复用现有分发批处理。原生桥 12 项通过，覆盖批次无效时无部分写入，以及签名批次被确认后队列清空。

Chrome 用真实本机分发、种子发布、PostgreSQL 17.12 和 Dimina worker 通过 E-HOST-01。清单与实际下载包的摘要相同，两次桥往返成功，签名上报令收件箱和分析 outbox 各新增一条。相同运行环境复验 BR-11 与 E-HOST-02。11.2 的其余三端仍待验。

[运行时回执](../gates/evidence/f7-local-web-published-telemetry/receipt.json) · [复验命令](../../examples/host-demo/web/README.md)
