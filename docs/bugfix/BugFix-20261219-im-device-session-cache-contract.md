# BF-20261219-IM-279 redis-cache 构建缺少设备绑定确认实现

## 现象

`mp-server` 使用默认 `im,redis-cache` feature 检查时，设备会话表面引用了 `DeviceSessionBinding` 的缓存序列化和 `DeviceSessionRepository::confirm_binding`，仓储实现却没有这些定义。

## 根因

设备会话缓存合同只在调用方和历史实现中保留，当前仓储文件缺少对应的 feature gate、SQL 返回类型和数据库确认调用，导致默认服务构建无法完成。

## 修复

为 `DeviceSessionBinding` 增加 `redis-cache` 条件下的 serde 派生，补充 `BindingConfirmation` 查询类型，并通过 `mp_auth.confirm_device_session` 复核缓存绑定的租户、宿主、设备、用户、会话以及有效期。

## 验证

- `cargo check --locked -p mp-server --features im,redis-cache` 通过，仅保留已有未使用代码警告。
- 使用重建的服务二进制和真实 Docker PostgreSQL、Redis、MinIO 执行原生群成员合同，2 项中 1 项通过。成员权限、角色回放、移除拒绝和三账号名册均通过。群资料场景因现有 `group-operations-native-roster` 探针不识别 `verify_group_info` 夹具而明确失败，未将其记为通过。
