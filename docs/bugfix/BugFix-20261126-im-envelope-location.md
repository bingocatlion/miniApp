# BF-20261126-70 Wire2 私聊静态位置

## 复现与原因

在已认证并完成同步的真实 Wire2 会话中调用 `messages.send`，发送带合法经纬度的 `MediaContent{LOCATION}`。生产网关联合用例的 RED 返回 `403 CONTENT_KIND_FORBIDDEN`。服务端发送预检与 SDK 的明文同步投影仅处理 PLAIN 文本。

## 修复

- 位置使用已有 PLAIN 私聊事务及信封格式。在写入前验证 `GeoPoint`、经纬度、精度半径和说明长度，说明中的提及按同一参与者规则处理。成功后按已有顺序写会话、消息、回执、双方 PTS 和投递事件。
- SDK 用已有 `MessageMediaGeo` 保存位置媒体及说明，规范历史同时保存原始 `MediaContent`。相同 `random_id` 和内容重试复用原消息序号。

## 回归用例

受限 PostgreSQL 17 与真实 Noise 网关发送静态位置，收件 SDK 在在线事件后检查 SQLite 的坐标、说明、64 位会话编号和 PTS。服务端 `getHistory` 和 SDK 缓存返回完整的同一位置内容。另一条位置在未消费推送时通过差量恢复，仍保留坐标。用例还验证请求重试以及缺少坐标、非有限坐标和超长说明的拒绝，失败请求与重试均不增加投递事件。
