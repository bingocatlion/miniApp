# BF-20261126-49 受限 IM 角色无法保存设备在线状态

真实 Wire2 登录后，受限 `ab_im_app` 在设备生命周期写入前执行 `CREATE TABLE IF NOT EXISTS`，返回 `permission denied for schema ab_im`。IM 基线迁移已经创建 `ab_im.admin_user_devices`。RED 在 Noise 握手成功后轮询该表，四秒后仍找不到在线记录。

连接上线和断开时将已认证租户传给持久化逻辑。写入使用 `TenantTx::run_for_app` 设置宿主绑定的租户，在租户匹配后直接更新迁移表。平台宿主账号可使用认证得到的协议账号编号。仍使用旧发布方法的调用方通过同租户旧用户记录完成写入。设备在线状态保存在 `capabilities.lifecycle_status`。

端到端回归用同一设备依次验证 `online`、`offline`、`online`，同时保留真实文本私聊在线推送和重连补拉的验收。

```sh
cargo test --locked -p mp-server --features im --test im_send_atomic_postgres_test \
  should_apply_postgres_wire2_dm_push_and_offline_difference_in_the_sdk -- --test-threads=1
```
