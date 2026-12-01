# PostgreSQL 设备批次在线通知补发

本机实库注入队列提交后的发布失败。位置 4–5 已入队，旧重放器认为两个同源死信都已解决，补发通知为 0。共享 MQ 的普通发布只安排异步发送，提交后的传输失败同样可能落在原始消费回执之外。

迁移 0136 在现有事件去重记录上保存待发布的设备分区、来源位置区间和下次尝试时间。它与队列行和设备计数一起提交。重投只补发同一个区间。兼容宿主自动运行 `mp_im::updates::event_bus::device_seq_notifications::spawn_device_seq_notifications`，由 PostgreSQL 行锁协调并发发布者。发布失败保留记录，设备已确认或过期的行从补发中排除。如位置 6 已确认，原批次 6–7 只补发位置 7，同设备后续位置 8 不会加入该通知。 [共享发布入口](../../crates/mp-im/src/updates/event_bus/device_seq_notifications.rs)

JetStream 等待发布回执，Core NATS 等待服务端处理发送缓冲。共享总线启动降级到 Basu 时，持久记录由可用的共享总线实例恢复。若进程在总线确认后、PostgreSQL 清除记录前退出，通知可能重投同一个 SEQ 区间。已无可用队列行则清除待发布标记。迁移之前的去重键照常保留。 [迁移](../../db/migrations/im/2026-12-01-000136_0136_im_device_seq_notifications/up.sql)

本机 PostgreSQL 17 使用受限 `ab_im_app` 角色连接真实 JetStream。工作器在没有目标流时留下待发布记录。创建流并重启后接收一次原区间 1–2，保留两条队列行和去重键，清除待发布字段。 [运行态验收](../../crates/mp-server/tests/updates_postgres_runtime_test.rs)
