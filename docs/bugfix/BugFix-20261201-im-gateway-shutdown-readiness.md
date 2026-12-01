# 独立 IM 网关在滚动更新时先摘流

## 问题

独立网关把 SIGTERM 直接交给 Actix。Actix 开始关闭监听时，就绪入口和 WebSocket 升级入口缺少可共同观察的排空状态。部署的旧节点需要在关闭监听前明确拒绝新的升级请求。

## 修复

进程收到 SIGTERM 后立即切换排空状态。就绪检查和新的 WebSocket 升级均返回 HTTP 503。已有连接可继续收发帧。5 秒后，Actix 开始关停 HTTP，收尾期限为 1 秒。随后网关等待断连快照及已领取的后台任务写回，并注销 Redis 节点。

独立部署的就绪探针间隔为 2 秒，一次失败即判定未就绪。Pod 保留 30 秒终止宽限期。

## 回归

在 PostgreSQL 与 Redis 隔离环境启动实际网关，建立一条 TLS WebSocket 连接后发送 SIGTERM。读取就绪响应并尝试新的 WebSocket 升级，验证两者均返回 503。通过已经建立的套接字发送 Ping 并读取 Pong。客户端随后关闭套接字，等待网关正常退出。

测试在旧版本上等待就绪 503 超时，数据库授权在两次测试中均保持有效。新版本输出 `STANDALONE_SHUTDOWN_READINESS_PASS readiness=503 upgrade=503 existing_pong=1`。

同一合同进入 Linux 镜像和源码包运行验收。本地 Kustomize 渲染合同检查探针频率、失败阈值和终止宽限期。 [进程合同](../../crates/mp-server/tests/im_platform_device_id_postgres_test/standalone_delivery/readiness.rs)
