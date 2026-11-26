# BF-20261126-64 · Web SDK 规范私聊历史

Rust SDK 已能读取和缓存 Wire2 私聊历史。Web 对外的列表和诊断历史入口仍以旧消息 ID 分页。Chrome RED 在调用 `getHistory` 时得到 `Unimplemented`。配置回归将宿主 `wire2_message_envelope_v2` 设置为 `true` 后，实际握手能力列表未包含 `im.envelope.v2`。

`MessagingClient.getHistory` 校验规范 DM 引用、唯一分页方向和正数十进制游标，调用同一实例的 Core 历史入口。消息位置、身份和引用输出为字符串。消息内容使用 Protocol 构建时生成的描述符按 ProtoJSON 投影。宿主提出能力且网关选中时，配置流程使用 Core 完成账号首次同步。

浏览器回归覆盖 `getState`、`getDifference`、首次会话快照与 `getHistory` 的顺序，断言大于 `2^53` 的位置和发件人、负的随机 ID、`i64::MAX` 设备和内容字段都能保真。缩小分页后仍使用已确认范围，RPC 总数保持不变。宿主开关默认关闭，错误类型覆盖数字游标、超界值和多方向参数。公开用法见 [WASM SDK](../../sdk/bindings-wasm/README.md)。
