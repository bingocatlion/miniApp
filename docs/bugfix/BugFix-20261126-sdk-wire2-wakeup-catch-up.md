# BF-20261126-45 Wire2 唤醒缺少 SDK 补拉

真实 WebSocket 和 Noise 握手完成后，测试服务端发送加密的 `WAKEUP(PUSH_OVERFLOW)`。RED 等待三秒后仍无 `updates.getDifference`。接通唤醒后，另一个 RED 暂停手动拉取，观察到仅发出 PTS `2147483648` 的请求。预期提交首批消息后还会从 `2147483649` 补拉。

`MessageClient` 合并待处理的账号同步唤醒。`ProtocolClientRuntime` 在同一执行器并行读取加密帧并驱动 v2 补拉，RPC 回调可继续处理。`SdkApi` 以弱引用注册同步管理器，原有协议观察者仍可接收全部唤醒。SDK 在持有差量槽时提交一轮同步。后来收到的唤醒等待差量槽释放，再读取设备游标。连接结束时，正在等待的补拉随接收任务结束。

```sh
cargo test --locked -p mp-sdk-core --features im --test wire2_envelope_sync should_catch_up_from_the_saved_device_cursor_when_wire2_sends_wakeup
cargo test --locked -p mp-sdk-core --features im --lib should_run_wakeup_catch_up_after_an_in_flight_difference_commits
```
