# 独立 Web 私聊置顶

独立网关未注册 `messages.toggleDialogPin`，Web 会话列表也未展示 SDK 已确认的置顶顺序。受测试的旧网关策略缺少该条目，旧页面没有置顶按钮。

- 将规范私聊的置顶及重排事务移到共享 IM 层。原宿主继续使用相同的权限入口和错误映射。独立网关验证协商能力、同步基线、宿主和当前私聊，提交后按账号发布状态。
- 置顶顺序与账号 SEQ 在一个 PostgreSQL 事务内提交。Web 保留草稿及当前会话，按 SDK 确认的置顶顺序更新列表。
- 真实跨设备验证收到、离线恢复和其他账号隔离。Chromium 使用冻结包，先登录再同设备复登，两次均从真实网关读取置顶和列表顺序。 [私聊置顶回执](../../openspec/changes/standalone-web-im/evidence/local-private-dialog-pin.json)
- Web 置顶按钮检测实例级 `setWire2DialogPinned` 导出。现有 WASM 保持冻结，网页实际提交置顶待生成新版 WASM 后验收。
