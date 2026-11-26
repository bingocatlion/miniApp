# BF-20261126-33 已释放的 DeviceReady 无生产消费者

首次同步任务提交并释放后会留在平台队列。现有生产启动列表没有注册该任务的消费者，钩子也缺少执行入口。

- 使用平台原有的 `async_job_runner` 租约。消费器只领取与回收 `im.device_ready`，其他任务保留原状态。
- 启动注册的钩子按顺序收到同一授权事件。失败沿用平台队列重试。欢迎消息的稳定键采用补充设计 §6.6 的 SHA-256 规范。
- 使用独立的 PG17 测试库验证真实 worker 启停、遗留任务恢复、单次重试、授权键、注册顺序和隔离。测试钩子通过唯一键保护持久副作用。

```sh
scripts/migrate/test-env.sh run -- cargo test --locked -p mp-server --features im,redis-cache \
  --test async_job_runner_test
```
