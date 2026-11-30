# IM Wire2 在首帧发送前登记回执

兼容宿主之前先写套接字，再保存 transport ID 与设备队列范围。客户端在发送调用返回前确认时，真实 `messages.msgsAck` 处理器返回 400，报告 `delivery msg_id mapping not found`。回归测试在第一次套接字发送期间触发确认，无需等待网络或定时器。

协议层选定同应用、账号和设备的合格连接并编码帧后，调用宿主的回执登记函数。登记成功才开始写套接字。没有合格连接或编码失败时没有需要登记的帧。仓储失败时设备队列保留待重放。套接字报错后登记的映射继续按原有效期保留，允许确实收到帧的连接确认。 [发送入口](../../crates/mp-im-protocol/src/server/message_server.rs) [宿主回归](../../crates/mp-server/src/messaging/push_bridge.rs)

协议库 444 项、独立 IM 库 676 项及兼容宿主 90 项通过。宿主回归在第一次套接字写入时完成确认并清理原批次。注入回执仓储故障时写入 0 帧，且仍可读取待重放队列。兼容回归也覆盖真实 PostgreSQL、Redis 和 NATS JetStream 环境中的既有 WebSocket 与事件总线路径。
