# BF-20261129-107 · Wire2 测试显式导入协议依赖

- `cargo test -p mp-server --features im,redis-cache,mq-nats --lib --no-run` 在 `envelope_activity.rs` 报 E0425。迁移入站处理时移除了宿主父模块的 `now_us` 导入，子模块仍通过 `use super::*` 隐式引用该函数。
- PostgreSQL 活动测试从 `im_protocol::wire2::channel` 直接导入 `now_us`。宿主重构同时验证实库集成目标和启用 `cfg(test)` 的 `--lib` 编译。两种目标覆盖的模块不同。
- 完整宿主测试目标重新编译成功。`should_record_sync_activity_only_for_the_verified_login_and_main_role` 在迁移后的原生 PostgreSQL 17.12 上运行，通过受限 IM 角色核对已验证登录与主连接的同步活动记录。
- 设备生命周期拆分时，完整测试目标还发现测试夹具依赖父模块的 `SealingConnection` 和 `WsOutboundConnection` 导入。夹具从协议 crate 和 `mp-im` 显式导入这两个类型，保留真实加密连接与注册行为。
- 显式导入后重新编译完整宿主测试目标，两个使用该夹具的 PG17 用例通过，覆盖跨节点恢复和首次同步后的 `DeviceReady`。
