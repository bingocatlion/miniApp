# Web IM 普通群回复

群消息已有规范历史和 `REPLY` 发送关系，网页只显示私聊回复入口。SDK 用私聊解析构造回复信封，会拒绝 `chat:<id>`。

群和私聊共享现有耐久回复方法。会话及原消息序号参与幂等指纹。网关继续在群写事务中核验当前资格和目标消息的可见区间。浏览器选择回复后保留原群草稿，明确拒绝后可取回回复正文和原目标。

SDK 用全宽十进制坐标回归，窄屏 Chromium 和 WebKit 验证键盘选择、入队和清空草稿。实网验证情况见群回复回执。 [验收回执](../../openspec/changes/standalone-web-im/evidence/local-web-group-reply.json)
