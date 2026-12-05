# F6 3.1 SDK 自有执行器关闭

上传队列写回后，SDK 关闭本实例的应用绑定与票据，并发布共享关闭结果。自有执行器上的关闭等待者可以先返回，最后一个等待者退出时触发执行器停机。外部关闭使用剩余的 5 秒预算。借用的宿主执行器继续调度。 [关闭契约](../detailed-design/sdk/mp-sdk-core.md#7-线程与-runtime-归属)

原有实例隔离用例与带暂停上传的并发关闭用例，各连续复跑 20 次通过。SQLite 重开后读取到原任务及暂停状态。原生运行时单测还验证了取消一个等待者后，另一个等待者仍能运行并收尾。 [红灯与修复记录](../bugfix/BugFix-20261205-foundation-shutdown-callers.md)

本地 Docker PG17、Redis 及实际服务进程的原生账号与分发合同共 19 项通过，5 项依赖额外平台环境的探针保留原忽略标记。验收覆盖 SDK 注册与登录、直接及持久队列上传、签名下载和 Store 同步。 [实库合同](../../crates/mp-server/tests/manifest_token_repository_postgres_contract_test.rs)

默认 SDK 425 项通过，保留 51 项既有忽略。仅启用原生 TLS 的 Foundation 5 项、启用 IM 的 UniFFI 158 项单测和 5 项宿主合同均通过。WASM `file,updates` 编译检查通过。OpenSpec 恢复 3.1 的完成状态，F6 为 57/73。 [OpenSpec 任务](../../openspec/changes/f6-sdk-core-and-bindings/tasks.md)
