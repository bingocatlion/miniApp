# BF-20261206-WEB-247 私聊已读回执随重连恢复

连接丢失时，尚未确认的已读位置原先持续等待退役 SDK。相同位置受浏览器的在途合并保护，因此在重连后仍可能卡在等待。

已读重放只发生在原 Auth 设备和账号再次核验通过后。适配器经替换连接重交一次相同的会话和完整位置，并丢弃旧连接的迟到结果。独立网关按单调读游标处理同位置重放，重复提交不会产生新的 PTS。

Chromium 和 Playwright WebKit 通过受控 SDK 验证两次提交属于不同连接、序号保持完整、旧失败被忽略，以及在替换连接确认后才清除未读并保留草稿。真实 Wire2 复验待 Docker 卷空间恢复。 [验收回执](../../openspec/changes/standalone-web-im/evidence/local-web-reconnect-read.json)
