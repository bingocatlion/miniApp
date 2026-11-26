# BF-20261127-10 · Web 会话更新回调位置

本地查询已保留完整 BigInt。会话更新回调使用旧 JSON 数字对象，JavaScript 解析时会舍入超过 2^53 的位置。Chrome RED 报告回调缺少完整的位置字段。

两个 WASM 更新监听入口共用会话事件投影。解析 `payloadJson` 后，可从 `positions` 读取 `top_message`、`read_inbox_max` 和 `read_outbox_max` 的十进制字符串。既有 `dialog` 和事件类型继续供原调用方使用。

Chrome 验证两个监听入口实际发出的回调与解析后的完整值。两份 TypeScript 声明支持同一字段。旧事件录制可缺省该字段。
