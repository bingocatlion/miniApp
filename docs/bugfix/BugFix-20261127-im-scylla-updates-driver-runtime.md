# BF-20261127-53 · Scylla Updates 驱动生命周期

`ProtocolServer::new_with_storage` 在 Tokio 中构造 `UpdatesManager`。选择 ScyllaDB 后，工厂在同一线程调用临时 runtime 的 `block_on`。真实 Scylla 回归在工厂入口收到 `Cannot start a runtime from within a runtime`。驱动连接的后台任务也依赖创建它的 runtime，连接工厂返回后仍需要该 runtime。

工厂创建的 Scylla 后端持有专用驱动 runtime。会话初始化和同步存储调用都提交到同一 runtime。多线程 Tokio 调用期间释放执行器工作线程，单线程 Tokio 和普通同步调用等待独立驱动线程返回。后端克隆共享同一 runtime，最后一个引用释放时以非阻塞方式关闭。传入已有会话的构造器继续使用调用方的会话生命周期。

真实 `ProtocolServer` 在独立的单线程 Tokio 进程中选择 ScyllaDB。测试释放服务器对象后继续调用计数器，重新打开后回读并递增，再用普通线程和多线程 Tokio 验证读写和释放。ScyllaDB 5.4.9 runtime 11 例、NATS JetStream 双节点 11 例、PostgreSQL 与 ScyllaDB 对照 12 例全部通过。
