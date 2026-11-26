# BF-20261127-02 Web 规范历史回复计数

Chrome 调用 `MessagingClient.getHistory`，夹具提供 `reply_count=2` 的规范原消息。RED 中 JSON 的 `replyCount` 为 `null`，预期为数值 2。Rust Core 已经提交回复注解，WASM 读取投影缺少该字段。

`Wire2HistoryMessage.replyCount` 返回已合并的正值计数。零回复消息沿用可选字段的类型，应用使用 `message.replyCount ?? 0` 显示默认值。构建和发布入口共享同一个 TypeScript 定义。

Chrome 用例核对 RPC 夹具回包、缩小页后读取缓存以及模拟临时断线时的计数一致，并回归完整的 64 位消息位置。使用 NodeNext 验证两份公开类型入口。
