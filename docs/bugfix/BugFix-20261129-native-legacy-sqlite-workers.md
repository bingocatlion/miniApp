# BF-20261129-20 · 兼容 SQLite 异步访问迁移到阻塞线程

## 复现

在单线程 Tokio 上，分别让独立 SQLite 连接持有兼容消息库和协议会话库的写锁。旧写入占住调用线程，直到持锁线程超时释放。测试分别报出 `legacy SQLite write occupied the executor until lock release` 和 `protocol SQLite write occupied the executor until lock release`。

## 修复

SDK 异步初始化在阻塞线程准备原生存储目录并打开配置的存储库。兼容消息库与键值库在阻塞线程打开连接、执行 SQL 并完成事务。清空和多步骤清理在同一事务内提交。协议 SQLite 在异步取得连接访问权后将查询交给阻塞线程，在操作结束前持有连接访问权。

保持同步构造器及旧表结构。直接运行在其他原生执行器的兼容库和协议库调用使用独立线程，并异步等待结果。

## 验证

真实写锁回归验证调用方能够提前释放锁，随后读取已提交结果。SQLite 键值库和协议会话库的非 Tokio 回归验证相同的写入、读取与删除接口。默认 SDK 通过 360 项，启用 SQLite 的 IM/P2P 套件通过 1,485 项，最后一轮文件队列及存储门禁通过 56 项。协议库启用 SQLite 后通过 274 项。 [SDK 回归示例](../../sdk/core/tests/rusqlite_storage_tests.rs)
