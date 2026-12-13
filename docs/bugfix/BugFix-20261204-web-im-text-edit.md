# 独立 Web IM 规范文本编辑

测试先复现三个问题。网关以 `RELATION_INVALID` 拒绝规范 `EDIT` 信封，原生 SDK 拒绝编辑注解，回复计数更新覆盖了缓存中的已编辑正文。启用编辑解码后，在线测试发现旧的去重逻辑仍保留原文。

迁移 0152 为原消息增加编辑正文、时间和版本。网关按当前应用及会话检查完整原消息标识，仅允许原作者编辑普通文本。相同操作键和内容重试返回原回执，修改重试正文返回 409。普通群按原消息的成员可见区间选择接收者，回复关系、原时间和消息位置持续沿用原值。

实时和差量消息在 `MessageAnnotations.live_edit` 携带完整修订，历史沿用 `edited_content`、`edit_date_ms` 和 `revision`。旧客户端可忽略新增字段并继续同步账号 PTS。新版原生 SDK 在同一批次提交正文、会话顶部预览及账号位置，按独立的文本修订及注解位置合并。会话快照用合并后的原消息生成顶部预览，迟到的旧快照不能恢复旧正文。网页回读确认的修订时显示「已编辑」。

本地验收使用真实 Auth、WSS、PostgreSQL 和 Chromium。运行 `pnpm --filter @mp/im-web test:acceptance:text-edit`，需要按 Web IM README 配套指定网关、迁移程序和原生示例。网页和绑定源码已接入编辑，真实网页提交需要生成新版 WASM。 [网关联验](../../openspec/changes/standalone-web-im/evidence/local-message-text-edit.json) [网页编辑联验](../../openspec/changes/standalone-web-im/evidence/local-web-compose-text-edit.json)
