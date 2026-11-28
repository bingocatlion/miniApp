# 浏览器 IM 发件箱

真实 Chrome 验收在断开已认证连接后报告 `client.queueWire2Text is not a function`。原生发件箱已有持久化重放，Web `MessagingClient` 和 WASM 应用会话缺少 IndexedDB 队列入口。

两种存储共用 UUIDv7 到 Wire2 `random_id` 的映射、载荷指纹和回执校验。IndexedDB 的提交事务保留账号和设备分区的唯一键，队列按持久化入队顺序恢复。重放期间遇到暂时错误时继续保留原载荷。浏览器状态用对象返回，64 位传输位置使用十进制字符串。

验收通过同宿主账号映射进入正式私聊策略。真实 Chrome 在断线后提交三条，刷新整个页面后恢复发送。PG17 验证三条消息只入库一次，账号间不能读到彼此队列，重复提交保留回执，退出的句柄需要重新认证。运行方式复用 [浏览器运行时合同](BugFix-20261127-im-wasm-push-token-lifecycle.md)。
