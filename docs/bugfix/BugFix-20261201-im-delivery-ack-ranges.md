# IM 回执按 Wire2 帧确认设备投递范围

同一设备先入队 1–2 和 3–4 两个批次。旧回归把 3–4 先送达客户端。确认其 transport ID 后，队列读回空列表，尚未发送的 1–2 消失。

新回执持久化帧内实际发出的首尾位置。确认 3–4 只删除这两条。累计游标仍停在未确认的前缀，设备上线后可继续取得 1–2。与累计游标相接的回执可推进游标，同一帧重复确认可再次尝试推进。历史记录缺少起点时保留队列供重放。 [Wire2 回归](../../crates/mp-server/src/messaging/push_bridge.rs)

PostgreSQL 通过 IM 0135 增加可空起点，ScyllaDB 初始化补充等价字段。两种数据库按设备分区和真实投递位置删除闭区间。Redis 核对成员载荷中的整数位置，两个相邻位置被舍入到同一个 ZSET 分值时也能分别确认。 [存储合同](../../crates/mp-server/tests/support/updates_store_parity_contract.rs) [部署顺序](../detailed-design/services/mp-im.md)

独立 IM 库 676 项通过，兼容宿主与 PostgreSQL 17.12、ScyllaDB 5.4.9、Redis 共 211 项通过。PostgreSQL 的迁移往返保留旧映射，ScyllaDB 启动升级后旧表中位置 4 的映射仍可读，起点为空。

扩大过滤条件时，Auth 会话 outbox 告警用例因断言旧 runbook 路径失败。从基线 `c1ac90df` 导出同一用例与配置后独立运行，复现相同失败。 [告警用例](../../crates/mp-server/src/monitoring/alert_rules.rs)
