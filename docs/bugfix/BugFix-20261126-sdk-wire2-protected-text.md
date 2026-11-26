# BF-20261126-69 Wire2 禁止转发文本同步

## 复现与原因

服务端允许 PLAIN 私聊文本声明 `MessageContent.noforwards = true`。SDK 在规范明文投影中拒绝该属性。经真实 Noise 收到包含这一条消息的差量时，SDK 返回 `Serialization("envelope v2 difference is outside the supported plain-message page contract")`，整页无法提交。

## 修复

- 规范 PLAIN 私聊文本照常投影，消息和 64 位 PTS 使用同一批次落盘。
- 原始 `StoredMessage` 保留 `noforwards`，规范历史读取可取回这一标记。转发写入与源消息鉴权由后续规范转发任务处理。

## 回归用例

- `should_apply_wire2_plain_text_with_forwarding_disabled` 验证真实 Noise 差量、SDK SQLite PTS、消息和本地规范历史中的 `noforwards`。历史夹具只提供差量位置的数据，覆盖足够时直接从缓存返回。
- PostgreSQL 生产网关联调通过实际 `messages.send` 发送受限文本，收件侧等待在线消息提交并从 SDK 历史取回标记，确认 PTS 只增加一次。
