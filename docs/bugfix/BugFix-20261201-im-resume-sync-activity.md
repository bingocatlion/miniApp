# BF-20261201-05 待同步连接恢复时补写同步会话

在受限 PostgreSQL 角色下阻断一份授权的首次同步会话写入。兼容网关仍认证成功，断开时保存了待同步连接的恢复令牌。目标兼容节点成功兑换该令牌，数据库仍缺少同步会话行，首个同步 RPC 前的断言失败。

两种网关通过共享 Wire2 接线读取已绑定的 v2 授权范围。首次认证与恢复均用幂等插入补齐缺失的行。已有行的创建时间、活跃时间和首次同步时间保留。首次主角色选择和 `getState` 回执成功入队仍分别负责刷新活动和释放 `DeviceReady`。

PG17 上复跑 `should_restore_missing_sync_activity_when_a_pending_connection_resumes`，目标节点在首个同步 RPC 前补齐了 `first_state_at` 为空的正确授权行。跨节点角色恢复、令牌单次兑换和 `should_release_device_ready_after_the_wire2_sync_response` 同时通过。
