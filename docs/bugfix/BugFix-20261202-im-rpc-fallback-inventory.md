# 兼容网关 RPC 清单的共享回退注册检查

独立 IM 工作流的兼容运行态作业中，RPC 清单通过 15 项、失败 2 项。失败断言分别在宿主适配器中查找 `acceptEncryption` 的回退条目和 `account.registerDevice` 的回退条目。生产目录已迁到 `mp-im`，宿主通过共享注册器使用目录。 [失败作业](https://github.com/bingocatlion/miniApp/actions/runs/46892005246/job/143498321976)

RPC 清单改为检查共享消息和杂项目录、显式 501、描述符鉴权和宿主委托。两个设备令牌方法在回退目录中仍可用。清单声明实现后，宿主先按清单注册原生方法，再将方法 ID 交给共享回退排除。生产代码、协议和验收清单中的状态保持原样。

本机对 `mp-server` 的 `im` 和 `im,redis-cache,mq-nats,scylla-backend` 两种构建运行完整 `rpc_stub_inventory_contract_test`。各通过 17 项，均无跳过，包含上述两项。后者使用与兼容运行态 CI 相同的 feature 集合。兼容运行态整套门禁另有 PostgreSQL、ScyllaDB、Redis 和 NATS 用例。 [修复后的 CI](https://github.com/bingocatlion/miniApp/actions/runs/46899367566)
