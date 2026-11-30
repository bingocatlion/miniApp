# QTS 确认重试补齐清理任务

## 原因

原消费者按本次是否推进 QTS 判断要不要建清理任务。如果水位已提交、任务写入失败，同一确认重试时水位没有变化，消费者会返回成功。RPC 路径也采用这套判断，并吞掉了存储错误。

## 修复

RPC 和消费者使用 `mp-im` 的 `confirm_qts`。它推进单调确认水位，读取当前已确认与已删除的水位，并为仍待处理的位置提交稳定 ID 的清理任务。幂等插入保留现有任务状态。已清理并归档的位置无需再次登记。计数器或任务写入失败由调用方接收，平台 RPC 返回内部错误，事件消费继续按原规则重试。

## 验证

共享库用例先提交 QTS 8，再注入任务存储失败。旧顺序在重试后仍查不到任务。修复后，同一确认补齐 `qts-confirmed:7:10:22:8`，较旧确认沿用最高水位，完成清理后重复确认仍保持空队列。

平台回归验证 QTS 单调确认、重复确认幂等、待清理指标、`messages.receivedQueue`、设备上线补投及Redis 离线 TTL。实库和消息队列合同通过。

```sh
cargo test --locked -p mp-im --features server --lib \
  qts_retry_repairs_missing_cleanup_without_requeueing_completed_watermarks
```
