# BF-20261127-32 · 客户端消息对象加密模式

F5 只接受客户端提交的明文消息对象。RED 中合规的 `MessageObject` 将 `encryption_mode` 改成 1 后，客户端校验仍返回通过。校验现在对模式 1、未定义的正值和负值返回 `VALIDATION_FAILED`，模式 0 继续使用原结构校验。

Wire2 `messages.send` 的请求使用 `MessageEnvelope`。真实 Noise 网关和 PostgreSQL 合同覆盖混合明文、sealed 的批次以及携带 E2EE 上下文的请求。两者返回 `400 E2EE_CONVERSATION_NOT_ENCRYPTED`。随后以同一批 `random_id` 提交明文会生成新回执，连续分配会话编号及双方 PTS。重放有效批次返回原回执且双方差量各只有一份。
