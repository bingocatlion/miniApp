# BF-20261201-12 ScyllaDB 兼容宿主无法读取规范私聊

双 SDK 在真实 ScyllaDB 和 PostgreSQL 上完成设备凭据交换。发送两条消息后，直接通过 Wire2 调用 `messages.getHistory`，得到 `501 IM_HISTORY_UNSUPPORTED`。历史 RPC 仍向 ScyllaDB 原生仓储读取 V2 时间线。

兼容网关对协商为 V2 的连接识别规范私聊坐标和会话选择器。`messages.getHistory`、`messages.getPeerDialogs` 和 `messages.readHistory` 复用 `mp-im` 的 PostgreSQL 处理器。原生仓储处理旧版历史和已读坐标，以及群组或频道选择器。通知引用和规范私聊标识按已认证租户、宿主和设备处理。 [服务接口](../detailed-design/services/mp-im.md)

PostgreSQL 17.12 与 ScyllaDB 5.4.9 的双 SDK 回归通过。历史分页返回实际提交的位置。`conv_…` 引用与用户选择器定位同一条会话记录。提交已读后，会话水位推进至最后一条消息，未读数从 2 变为 0。空历史请求继续返回旧处理器的 `peer is required` 校验。ScyllaDB CI 作业加入此用例。

完整平台 Wire2 测试目标通过 32 项，失败 0 项，10 项按原配置忽略。
