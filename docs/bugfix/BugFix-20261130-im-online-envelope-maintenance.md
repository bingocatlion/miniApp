# 独立网关的在线同步维护

独立 Wire2 网关会在认证和同步请求时记录活动。连接完成首同步后保持在线且无业务请求时，旧独立入口缺少周期任务，无法刷新陈旧的在线授权或清理过期恢复快照。兼容网关已经具备两项维护。

两种网关现在共用 `mp-im::envelope::activity`。同一节点按租户和应用归并可推送的 v2 连接，每 500 个授权写入一批。任务启动一小时后首次扫描，只刷新超过一天的记录。之后分批删除过期恢复快照。兼容网关将任务纳入原有生命周期句柄，独立进程在收到关闭信号后于原有后台任务等待期限内等待当前操作结束。

## 验证

实库回归在真实 Wire2 首同步后触发未实现失败。接入共享任务后，一小时到点刷新在线授权，保留同设备离线授权的活动时间。受限 IM 角色分两批删除 501 条过期快照，并保留一条有效快照。PostgreSQL 17.12、Redis 和 Wire2 的信封合同 16 项通过，共享库 766 项通过。

重新构建独立 IM 二进制后，独立 Auth 和多网关在真实 PostgreSQL、Redis 与 WSS 上通过收发、断线后补齐五条消息、P2P 吊销及进程关闭。兼容在线活动与停机 2 项，以及首同步响应入队后释放 `DeviceReady` 1 项通过。

```sh
cargo test --locked -p mp-server --features im,redis-cache,mq-nats \
  --test message_envelope_sync_postgres_test \
  standalone::should_refresh_idle_standalone_envelope_connection_on_the_hour -- --exact
```
