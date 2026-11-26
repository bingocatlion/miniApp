# BF-20261126-35 实时推送桥漏用宿主范围

实时更新事件已带 `app_id`，但生产推送桥的账号广播和指定设备投递使用了按账号或设备查找的通用入口。同一账号和设备号可在多条独立认证连接中出现。实际 Noise 夹具中的另一个宿主会收到出站帧。

推送桥把宿主范围交给协议投递入口。账号广播先选当前宿主的目标设备，再按宿主、账号和设备发送。指定设备投递在编码帧之前筛掉其他授权范围的连接。可接收推送的连接仍由角色和同步闸门决定。每台设备分配的 `msg_id` 继续用于 `messages.msgsAck`，旧事件的缺省宿主按现有配置解析。

回归通过同一设备公钥建立两个宿主的 v2 连接，另有当前宿主的第二台设备。检查账号广播、指定设备推送和缺省宿主事件各自选中的连接，并解密收到的帧确认更新内容和 `msg_id`。

```sh
cargo test --locked -p mp-server --features im,redis-cache --lib \
  should_deliver_only_to_the_notification_app_when_an_account_and_device_are_shared
```
