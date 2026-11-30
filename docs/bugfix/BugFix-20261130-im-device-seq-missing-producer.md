# 设备 SEQ 写入缺少生产者时丢失重试

## 原因

设备 SEQ 消费者先写去重记录，再校验是否配置推送生产者。第一次返回缺少生产者，随后的重试看见已领取的 ID 并返回成功。此时设备队列没有写入，死信也没有生成。

## 修复

四类 Updates 写入迁入 `mp-im`。设备 SEQ 在领取前校验仓储和生产者。生产者缺失会按批处理重试上限进入死信，原事件 ID 仍可领取。兼容宿主注入去重计数器回调并保留现有日志字段。

## 验证

在共享模块复现原有执行顺序。常规存储用例通过，缺少生产者的回归在去重记录已写入时失败。修复后，补齐生产者并重新提交原事件只写入一个设备队列更新并发布一次推送事件。兼容宿主合同从死信提取原事件并重投。

```sh
cargo test --locked -p mp-im --features server --lib updates::event_bus::write_events::tests
cargo test --locked -p mp-server --features im,redis-cache,mq-nats --lib \
  consumer_can_retry_device_seq_from_dead_letter_after_producer_configuration
```
