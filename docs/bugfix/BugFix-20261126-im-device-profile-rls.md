# BF-20261126-19 InitConnection 设备资料租户事务

设备资料的查询带租户、app、账号与设备谓词。旧 PostgreSQL 写入直接从连接池执行，RLS 所需租户设置为空。写入与回执读取分属两次提交，并发写入可能先于回执读取替换该行。

- RED 使用迁移后的 PostgreSQL 17 及继承 `ab_im_app` 的非超级用户。写入返回 `new row violates row-level security policy: tenant context is unset`。
- GREEN 由仓储用 `TenantTx` 绑定服务端认证范围，访问 `ab_im.device_profile_records`。写入和本次版本的返回共用事务。同一记录的八次并发更新各自返回唯一的 1 到 8 版本。
- 受限登录切换 `search_path=public` 后仍可读回资料，其他租户的相同设备范围查不到此行。事务结束后直接查询看不到行。
