# BF-20261127-40 · IM PostgreSQL 重试 worker 的启动权限

PG17 RED 使用真实的非超级用户和迁移后的数据库。生产构造入口尝试创建 Updates 表，在 `ab_im` schema 返回权限错误。

Updates 启动校验迁移安装的 `ab_im` 表及 `search_path`。推送入队使用宿主租户事务。轮询、认领、回收过期认领及终态更新使用事务级 `ab_im_worker` 角色。普通诊断读取继续按应用登录权限执行。

PG17 验收使用一个连接证明成功及失败后角色均恢复。正确 `search_path` 下可接管待重试任务。错误 `search_path` 在启动时失败。移除 worker 角色授权后，队列轮询返回权限错误。
