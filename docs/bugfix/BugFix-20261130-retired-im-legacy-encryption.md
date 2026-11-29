# 退役旧 IM 预密钥与秘密聊天

F5 D10 退役上游应用层加密接口。兼容网关仍注册 `e2ee.*` 的七个预密钥和设备方法，以及 `messages.discardEncryption`、`messages.setEncryptedTyping`、`messages.readEncryptedHistory`、`messages.sendEncrypted`、`messages.sendEncryptedFile` 和 `messages.sendEncryptedService`。

## 实现

- 移除两个处理器及最后一个调用者已删除的账号错误映射。两个网关共用 Wire2 退役方法表，保留原方法号。待认证连接调用这些编号时返回状态 12 `METHOD_NOT_SUPPORTED`，不会进入业务处理器。
- 保留既有 DH 配置和账号退出入口。正常 Noise/Wire2 传输、普通私聊和证书 P2P 继续使用各自的现行实现。
- 移除针对已退役行为的源码断言和实时 Tempo 测试。Grafana 保留旧追踪的历史查询，文件、Updates、推送及 RPC 的现行验证继续运行。

## 回归

- RED 阶段在迁移后的 PG17 运行兼容网关注册合同，断言失败并输出 `{"method_id":537693224,"wire_name":"e2ee.uploadIdentityKey"} is still registered`。
- 独立网关通过回环 TCP 测试。认证会话完成正常加密 RPC，待认证会话收到 `e2ee.getDevices` 和 `messages.sendEncrypted` 的退役错误。常规套件通过 625 项，另以临时 Redis 显式运行已标记的并发快照测试 1 项。
- PG17 兼容网关通过 3 项真实接入测试，验证 49 个退役方法、两端在线互发 2 条与离线补齐 5 条，以及 SDK 证书 P2P 登记。RPC 清单、源码边界和 Grafana 合计 52 项通过。
- 按 ADR-0007 恢复 C04，验证缺失核心租户触发外键失败，有租户时写入开发者账号，终端账号与 IM 映射表无新增。PG17 对齐套件 12 项通过。
- `cargo check -p mp-server --features im` 通过，输出无编译告警。

## 外推追踪回归

清理旧 Tempo 用例后执行剩余验收，离线外推用例只捕获到 `push.enqueue`，缺少 `push.terminal_failure`。派发和调用供应商的 Tokio 任务现继承父 span 及追踪订阅器，供应商请求和失效令牌清理按异步轮询进入 span。无供应商分支先发出终态追踪，再写失败记录。验收等待该记录后关闭采集器，并核对终态与入队的 trace ID 一致。重试耗尽的验收查验实际执行此转换的重试 worker。

本地 OTLP 捕获和源码验收共通过 6 项。终态关联用例独立重跑 10 次均通过。推送桥和观测测试通过 31 项，其中 5 项用临时 Redis 与 NATS 显式执行。当前工作环境没有启动 Collector、Tempo 和 Grafana，两项实机查询用例仍待执行。
