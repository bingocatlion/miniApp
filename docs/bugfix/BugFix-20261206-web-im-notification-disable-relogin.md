# BF-20261206-WEB-235 通知退订在复登后重放原版本

关闭消息通知后，浏览器立即停用 Worker 绑定。网关提交退订但回执丢失时，刷新后会获得新的 Auth 会话。新会话查询没有原会话的订阅版本。旧实现把空版本当成已关闭，提前清除了重试提示，原 PushManager 订阅仍在浏览器中。

修复前，真实 Chromium、Auth、Wire2 和 PostgreSQL 的集成用例在 `retry must release the native subscription after a real reload` 断言处失败。用例先核对了网关 200 回执、库内密文清空和 Worker 绑定移除，再阻断浏览器获取回执。等待期间仍能收到实际私聊，但页面收起了原提醒且旧点击没有触发导航。

浏览器按应用、账号和设备密钥保存原退订版本，复登后请求同一个 UUID。网关允许原会话或同一范围中签发时间更新的会话停用该版本。版本和会话检查与退订写入原子执行。订阅已停用时允许重放，较早会话、其他设备和已被替换的版本返回冲突。收到回执并核对本机版本后释放 PushManager 订阅。

停用记录会在同一次更新中归入完成退订的会话。补充用例复现了保留旧所有者时，旧会话用已停用版本重新登记得到 200。归属更新后，两个引擎验证该请求返回 409，较新会话仍能回读停用状态。 [真实退订回执](../../openspec/changes/standalone-web-im/evidence/local-web-notification-disable-relogin.json)

验收入口为 `pnpm --filter @mp/im-web test:acceptance:push-subscription`。跨标签页立即停止提醒仍由现有浏览器兼容用例覆盖。同设备的正常 Web IM 界面遵循排他标签页租约，真实复登用例按此流程运行。

Chromium 原生 FCM 复验在网关提交后丢弃回执。复登重试结束后，直接通过浏览器 PushManager 确认原订阅已经释放。重新开启通知并关闭聊天标签页后，真实 Worker 收到新版本的无正文通知。 [原生 FCM 恢复回执](../../openspec/changes/standalone-web-im/evidence/local-web-notification-disable-native-fcm.json)
