# 独立网关建群与账户状态中继

编号：BF-20261203-WEB-14。范围：Wire2 独立网关、RPC 策略目录、Redis 账户状态传输。

## 根因

共享群仓储和异步控制器存在，但网关装配没有注册 `messages.createChat`，正式 RPC 策略目录也没有对应条目。Redis 中继只接受消息 PTS 和输入状态，不能投递已经持久化的群资料 `UpdateState`。

## 修复与边界

- `with_postgres_envelope` 注册稳定群控制器，共用宿主配额与提交后发布回调。成员状态转换为零消息位置的 `UpdateMessage`。
- RPC 策略声明此方法为认证写操作，经过既有限流和审计入口。旧连接依旧返回原 501。
- Redis 发布将状态编码为已有的 Realtime 通知外形，接收端校验应用/账号、广播范围、状态 SEQ、键长、版本、数据大小和墓碑。状态位置只保留在 `StateEntry.seq`；不分配消息 PTS/QTS 或容器 SEQ。
- 通知失败不回滚已经提交的群；恢复继续使用 PostgreSQL 的账户状态。

## TDD 与验证

合法状态接收测试先运行时失败，补接收后通过；畸形条目测试先失败于 `zero position must be rejected`，补结构约束后通过；发送工厂显式 stub 先运行时失败，再补编码。期间低磁盘保护中止不是 RED。发送完成后 IM 库回归为 922 通过、0 失败、5 个原有忽略项。

网关装配测试先在实际 dispatcher 返回 `InvalidConstructorId`，其余 31 项实库合同通过；注册后通过。RPC 目录测试先失败于匹配条目 0/1，增补后通过。之后添加的真实 Redis 用例是已有实现的特征化集成验证：两个独立网关、两个真实订阅、两条 Noise 链路分别收到创建者及受邀者状态，并成功解密。夹具先检查本机 Redis 容器标签、回环绑定与端口，使用随机 keyspace，不清空共享 Redis。

身份由可信测试宿主绑定；这不是完整 Auth/JWT、WebSocket/TLS 或浏览器验收。SDK 持久操作、当前群资料、角色、群消息和浏览器仍待实现。严格 Clippy 的 9 项原有错误仍未通过，涉及文件已逐一与 HEAD 比对一致。当前证据见 `openspec/changes/standalone-web-im/evidence/local-group-gateway.json`。
