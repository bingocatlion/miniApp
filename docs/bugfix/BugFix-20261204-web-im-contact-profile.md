# 独立 Web IM 私聊联系人资料

通过用户名或昵称打开私聊后，聊天标题栏的头像可查看公开昵称和用户名。关闭资料页可继续编辑当前草稿。

服务从当前已选私聊解析规范对端 ID，通过认证 SDK 重新读取资料，验证返回身份并投影两个公开字段。会话代次变化后，成功结果和读取错误均失效。资料对话框关闭后恢复到头像按钮。临时读取故障时提供重试。

Chromium 的 RED 验证了原工作区缺少入口。服务层的 RED 验证了切走再切回同一会话后，旧查询失败仍可传回。回归包含 Chromium、WebKit 窄屏键盘交互和真实 Auth/独立 Wire2 中对方用户名的匹配。 [验收回执](../../openspec/changes/standalone-web-im/evidence/local-web-contact-profile.json)
