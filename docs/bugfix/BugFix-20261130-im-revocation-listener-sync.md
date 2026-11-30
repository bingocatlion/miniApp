# IM 在线撤销回执漏过当前轮询

## 复现

在实际 PostgreSQL 与 Redis 的一组 Wire2 合同中，会话撤销已提交，等待 OAuth worker 当轮转发 Redis 回执的用例仍偶尔超时。单独复跑可能成功。

新增回归在 worker 已订阅后，暂存专用监听连接的 PostgreSQL 入站数据，直到客户端发送下一条命令。提交一条已完成的宿主会话撤销作业后只执行一轮 worker。旧实现触发两秒等待超时。

## 修复

旧轮询只读取当时可取到的通知。专用监听连接现在先执行 `SELECT 1`，完成一次数据库往返后读取待处理通知。PostgreSQL 17 在空闲会话处理排队的通知后返回 `ReadyForQuery`。读取通知和复核已提交作业继续纳入既有 500 毫秒轮询期限。 [libpq 异步通知文档](https://www.postgresql.org/docs/16/libpq-notify.html) [PostgreSQL 17 后端实现](https://github.com/postgres/postgres/blob/REL_17_STABLE/src/backend/tcop/postgres.c#L4363-L4371)

OAuth worker 从数据库复核作业完成状态和允许的撤销原因，再向 Redis 发布作业编号和原因。IM 网关收到回执后复核在线授权，并定期执行数据库兜底扫描。

## 验证

PostgreSQL 17.12 和实际 Redis 上，OAuth 撤销合同 4 项与 Wire2 在线投递合同 7 项全部通过。覆盖延迟通知、发布内容校验、租户撤销时保留清单令牌、兜底前关闭会话、跨网关私聊、P2P 信令和证书撤销。兼容网关跨节点信令夹具仍记录会话 outbox 与授权到期扫描的数据库权限告警。

```sh
cargo test --locked -p mp-server --features im,redis-cache,mq-nats \
  --test oauth_revocation_worker_postgres_contract_test \
  --test im_platform_online_delivery_postgres_test \
  -- --include-ignored --test-threads=1
```
