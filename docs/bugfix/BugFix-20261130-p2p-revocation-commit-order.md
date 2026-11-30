# P2P 吊销事务乱序提交导致兼容网关漏发

## 复现

两个 PostgreSQL 事务依次取得事件 ID。先提交较大 ID，等待已认证的 Wire2 客户端收到更新，再提交较小 ID。旧兼容网关的游标只向前推进，客户端等待较小 ID 对应的失效更新 14 秒后超时。

## 修复

两种网关共用 `mp-im::p2p::peer_revocation::delivery`。每个应用维护独立游标，每 10 秒回扫仍保留的事件。节点按事件 ID 去重，也会检查此前跳过的较小 ID。常规轮询间隔为一秒，每个应用每页最多读 256 条。读完满页后立即继续。

兼容网关继续通过数据库映射解析宿主租户，并在发送时查询同应用的在线账号。独立网关继续按配置和已认证连接核对租户与应用。宿主负责在线接收者与加密 Wire2 投递。

## 验证

真实 PostgreSQL 17.12、Redis 和 Wire2 上，兼容网关 8 项合同通过。新增回归按提交顺序收到两个事件，含后提交的较小 ID。共享库 766 项通过，其中游标测试校验回扫不会再次投递较大 ID。

用重新构建的 `mp-im-gateway` 和 `MP_TEST_STANDALONE_P2P=1` 运行独立 Auth 与多网关合同。证书换钥后，同宿主连接收到失效通知，旧发现记录被清理，旧证明的注册和邮箱写入均被拒绝，其他宿主记录保持可见。

```sh
cargo test --locked -p mp-server --features im,redis-cache,mq-nats \
  --test im_platform_online_delivery_postgres_test \
  should_deliver_peer_revocations_committed_out_of_id_order -- --exact
```
