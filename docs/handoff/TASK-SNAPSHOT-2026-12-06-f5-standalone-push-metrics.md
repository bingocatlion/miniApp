# F5 独立 IM 网关的推送凭据指标

独立 `mp-im-gateway` 的 `GET /metrics` 输出 `mp_im_push_credential_invalid_total`。首次投递和重试共用供应商调用入口。供应商明确拒绝凭据后，入口按实际供应商计一次，现有终态记录、版本核对和宿主管理员通知继续执行。采集结果只包含 APNs、FCM 与 Harmony 三个固定标签值。 [指标与接入说明](../detailed-design/services/mp-im.md)

在同一套本机 Docker PostgreSQL 17、Redis 7 和 140 条 CoreIm 迁移上，旧网关对采集请求返回 404，新网关返回 200 以及三条零值序列。供应商夹具返回凭据拒绝时，观测回调核实为一条 FCM 事件。暂时失败仍进入重试队列。导出测试读取非零样本，分别核对 APNs 与 Harmony 的计数，以及 FCM 的零值。

进程验收显式使用 CoreIm 迁移工具，复用独立 Auth 和双网关夹具。六项进程合同全部通过，覆盖跨节点投递、断线补齐、重试、P2P 吊销、就绪权限故障和两种停机排空配置。独立库通过 917 项测试，另跑的 4 项 Redis 用例也通过。导出合同同时接入镜像和可搬移源码包的进程验证。 [本机回执](../gates/evidence/f5-standalone-push-metrics-20261206/receipt.json)

F5 真机推送、实体设备 P2P 和 G4 仍按原任务跟踪。 [OpenSpec 任务](../../openspec/changes/f5-im-p2p-runtime/tasks.md)
