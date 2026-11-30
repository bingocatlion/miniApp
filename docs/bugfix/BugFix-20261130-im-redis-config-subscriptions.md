# IM Redis 配置通知与订阅释放

## 复现

两个配置中心在同一进程和同一秒内启动时，原实现用相同的进程号和秒级时间拼成通知来源。Redis 已向两个订阅者广播，第二个中心把第一个中心的通知当作自己的通知过滤。监听线程同时持有广播发送端，最后一个中心释放后，线程仍在等待 Redis，watcher 一直收不到关闭信号。

## 修复

- 配置中心和存储迁移工具迁入 `mp-im`，平台导出原有路径。Redis 的键名、版本计数和序列化字段保持兼容。
- 各中心使用独立 UUID。来源实例保留一次本地通知，其他实例接收 Redis 广播。
- Redis 订阅使用带超时的连接，监听线程只保存弱发送端。空闲读超时后重新检查中心是否仍存在。连接故障时重连，线程启动失败时返回错误。

## 验证

用独立 Redis 启动两个配置中心，等待 Redis 确认两个订阅后写入配置。另一个回归保留 watcher，释放 idle 配置中心。修复前两项分别在等待远端变更和等待关闭信号时超时。

修复后，独立 IM 的 Redis 库测试 650 项及 Redis state 合同 4 项通过。独立网关和平台 IM 的 Redis、NATS、Scylla 组合均通过编译检查。

```sh
scripts/migrate/test-env.sh run -- scripts/test/run-cargo-test-strict.sh \
  --label im-updates-shared-redis -- \
  cargo test --locked -p mp-im --features redis-cache --lib updates::config_center::tests \
  -- --include-ignored
```
