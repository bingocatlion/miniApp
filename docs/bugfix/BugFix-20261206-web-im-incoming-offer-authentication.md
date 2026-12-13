# 设备邀约验证通过后再显示来电

原来电界面根据 Wire2 事件坐标直接显示，即使设备适配器随后拒绝密文。现在收到邀约后先取得本地信令句柄，提交给设备适配器验证。接听复用同一份已验证的 SDP，同一通话更换邀约密文时会被拒绝。认证失败或等待期间收到挂断时释放原句柄。

回归先复现验证期间出现弹窗，然后验证密文损坏、晚到的验证结果和后续有效邀约。真实浏览器和 Coturn 核对媒体只在接听时启动。 [验收回执](../../openspec/changes/standalone-web-im/evidence/local-web-incoming-offer-authentication.json)
