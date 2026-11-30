# 限制设备 SEQ 推送目标

## 原因

协议推送桥对所有通知使用同一广播规则。设备 SEQ 通知缺少设备列表或包含非正数时，也会向账号的在线连接广播。Redis 在本地投递前发布同一通知，外推策略只检查消息内容。

## 修复

通用协议推送桥迁入 `mp-im`。设备 SEQ 必须提供正数设备目标，携带队列设备标识时所有目标必须匹配该设备。本地 WebSocket、Redis 入队和外推策略均使用共享校验。普通通知保留默认应用和设备广播规则。推送桥日志记录目标范围、数量和载荷是否存在。

## 验证

旧分支把空设备列表解析为广播。回归覆盖空列表、广播占位值及队列标识与实际目标不一致，另验证同账号两个在线设备时只有指定设备收到有效事件。外推策略拒绝带无效目标的设备 SEQ。

```sh
cargo test --locked -p mp-im --features external-push --lib push::
cargo test --locked -p mp-server --features im,redis-cache,mq-nats --lib messaging::push_bridge::
```
