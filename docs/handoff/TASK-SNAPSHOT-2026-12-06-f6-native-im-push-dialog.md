# F6 12.2 原生 SDK 的普通私聊通知解析

普通私聊推送使用 Wire2 `conv_…` 引用，应用绑定的原生 `ImClient` 此前没有解析入口。Swift 和 Kotlin 现在可以异步调用 `resolvePrivatePushPeer`。SDK 使用当前应用和账号的已认证 Wire2 会话解析引用，并在返回前再次检查应用绑定。宿主用返回的对端账号 ID 打开常规私聊。 [调用示例](../detailed-design/sdk/bindings.md#普通私聊通知跳转)

本机 PostgreSQL 17、Auth 和 Wire2 合同中的两名宿主账号完成断线重连，按持久位置补齐五条消息。测试再用 PostgreSQL 保存的真实 `push_ref` 请求当前网关，两端都得到对方的账号 ID。未知引用返回空，传入另一种引用格式时网关拒绝，登出后旧句柄不能继续查询。实现前的合同在未实现入口触发运行时失败，实现后通过。另两条实库合同复验双宿主 G4 消息补齐，以及设备推送令牌换绑与两个账号退出。生成的 Swift 和 Kotlin/JVM 调用样例编译通过。 [机器回执](../gates/evidence/f6-local-native-im-push-dialog-20261206/receipt.json)

```sh
scripts/migrate/test-env.sh run -- cargo test --locked -p mp-server \
  --features im,redis-cache --test im_platform_device_id_postgres_test -- \
  --exact --test-threads=1 should_reconnect_bound_native_im_over_wss \
  should_complete_g4_im_gate_for_two_bound_hosts \
  should_rotate_and_clear_platform_push_tokens_in_postgres
```

F6 已完成 61/73。原生演示的系统通知点击及 APNs、FCM、Harmony 真机送达仍由 12.2 和 F7 12.3 跟踪。

绑定库单测 168 项、宿主集成及绑定生成 14 项全部通过。UDL 过滤用例确认关闭 `host` 或 `im` 时未导出新入口。
