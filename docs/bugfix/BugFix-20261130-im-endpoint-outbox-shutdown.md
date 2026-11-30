# 兼容 IM 网关关闭时设备端点 outbox 仍在派发

## 复现

为兼容网关注入带一条已领取事件的仓储，随后挂起 broker 发布回执。旧网关发出停止信号即完成关闭，当前批次的租约尚未写回。回归断言触发 `gateway returned before the outbox event settled`。

## 修复

兼容网关把仓储、授权与 broker 交给 `mp-im::push::endpoint_outbox`，并将返回的 `PeriodicTask` 纳入网关停机等待。停止信号优先于下一轮轮询，已开始的批次继续完成发布、确认或失败重排。停机等待取消后，后续调用可以继续等待同一任务。

兼容调用方与独立网关的定时入口共用批次执行及失败日志。两者继续沿用现有扫描频率、批次大小和租约处理。

## 验证

派发器 4 项测试通过。新增回归取消首次停机等待，释放 broker 后再次等待成功，并以原事件 ID、节点和租约令牌确认一次。PostgreSQL 17.12 与 NATS JetStream 4 项合同通过，覆盖 broker 确认、另一节点接管、进程重开、租户隔离和设备换绑。

兼容协议服务 43 项通过。独立网关库首轮继承了集成夹具的 `EVENT_BUS_NATS_URL`，触发两个默认配置断言失败。仅为独立库运行移除该环境变量，保留真实 Redis 并执行四条慢速用例，753 项全部通过。基础库及独立网关构建检查通过。

```sh
cargo test --locked -p mp-server --features im,redis-cache,mq-nats --lib \
  device_token_endpoint_outbox_dispatcher -- --test-threads=1
```
