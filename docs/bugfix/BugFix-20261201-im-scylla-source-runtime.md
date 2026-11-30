# ScyllaDB 源码包双 SDK 运行验收

源码包的 ScyllaDB 构建已有空库启动检查。双 SDK 的 ScyllaDB 用例原先直接创建进程内兼容网关，无法证明随包发布的 `mp-server` 能完成平台认证、消息收发与断线补齐。

旧夹具收到兼容宿主二进制路径后仍通过进程内测试，回执缺少 `gatewayMode`。加入 `packaged-scylla` 断言后，验收在旧夹具上失败。

`--runtime-scylla` 构建并保留迁移目录下的兼容宿主。夹具为 Auth 和 IM 建立各自的非所有者 PostgreSQL 登录，并启动包内两个进程。IM 使用 ScyllaDB 仓储、Redis 节点登记和 NATS JetStream 更新总线。就绪检查通过后，夹具通过 HTTPS 获取并验证签名的 Wire2 密钥。SDK 用包内 Auth 发放的凭据连接 WSS。

`ed7fe921` 的归档进程在 PostgreSQL 17.12 与 ScyllaDB 5.4.9 完成双 SDK 联调，回执 `01a22e2d-8c11-749f-b7bc-e6155f9816c5` 确认在线位置 1–2、离线位置 3–7、PTS 增量 5。 [运行入口](../../scripts/test/im-host-source-bundle-test.sh)

`--runtime-scylla` 完整运行通过 5 项进程合同。PostgreSQL 独立网关回执 `01a22e37-6017-76eb-b942-578c5321e587` 和 ScyllaDB 兼容宿主回执 `01a22e37-75c5-7041-a831-b278287c697f` 记录相同的位置及 PTS 增量。

首次工作区全套回归时，临时 ScyllaDB 虚拟机退出，3 项用例丢失数据库连接。重建隔离环境后复跑得到 32 项通过、0 项失败，10 项维持原有独立运行配置。
