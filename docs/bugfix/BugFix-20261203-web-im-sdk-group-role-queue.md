# 原生 SDK 群角色变更支持持久重放

群角色变更现可保存到已有 SQLite 群操作队列，原先队列只支持创建、邀请和移除。角色操作的正反方向与原 UUID 绑定。连接断开、确认丢失或响应内容无法确认提交时，保留待执行记录，继续发送原请求。版本 2 升级保留旧请求和结果。

正常 Cargo RED 有 19 项既有测试通过，新用例在角色变更占位函数失败。实现后隔离 Rust 和完整特性下的 Cargo 队列合同各 20/20。真实 Auth/WSS 及浏览器入口仍待执行。 [本地验收](../../openspec/changes/standalone-web-im/evidence/local-sdk-group-role-queue.json)
