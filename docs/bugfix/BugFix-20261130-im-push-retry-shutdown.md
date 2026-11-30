# IM 外推重试在停机时完成当前任务

## 原因

兼容网关关闭时发送停止信号后立即释放重试句柄。重试 worker 只在两次轮询之间检查信号，当前批次仍可能领取下一条记录。宿主返回关闭完成时，供应商调用和重试状态写回仍可能在执行。

## 修复

重试复用 `mp_im::PeriodicTask`。停机信号优先于定时触发，并在每次领取前再次检查。已领取的任务继续完成供应商调用及持久状态写回。

兼容宿主先通知重试停止领取，随后等待重试退出，再关闭 Redis 同伴转发。取消停机等待后，下一次停机继续等待同一任务。旧调用方仍可只发送停止信号。

## 验证

回归准备两条到期任务并阻塞第一条供应商调用。旧实现提前返回停机完成，触发 `gateway returned before the claimed retry settled` 断言。

修复后可连续取消两次停机等待。放行供应商后，第一条任务写回成功，第二条仍待处理，尝试次数为零。共享外推和真实 Redis 组合 730 项通过。

平台定向测试 124 项、PostgreSQL 17.12、Redis 和 JetStream 集成合同 67 项通过。合同覆盖持久推送重试、跨网关私聊和 P2P、在线撤销以及断连恢复。基础库、独立网关和平台 ScyllaDB feature 组合构建检查通过。

```sh
cargo test --locked -p mp-server --features im,redis-cache,mq-nats --lib \
  protocol_server_shutdown_waits_for_claimed_external_push_retry
```
