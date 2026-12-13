# BF-20261210-WEB-268 通知回退时重新检查原页面

现有 IM 标签页等待通知地址确认时可能整页跳到账号页。旧 Worker 超时后仍尝试导航先前取得的客户端。受控回归记录了 `replaced the existing tab`，预期为另开 IM。

超时后按客户端 ID 重新查询当前文档，并复核原订阅有效期。原 IM 页面仍存在时使用该客户端。原客户端消失或已离开时，按原有回退流程打开专用 IM 地址。

Chromium 运行实际 Worker 和浏览器客户端查询。测试使用合成点击并记录聚焦及导航调用，验证整页跳往账号页时旧客户端已消失，账号页留在原址，Worker 请求另开 IM。Chromium 的同文档历史修改继续由页面确认机制处理。系统通知栏点击仍待验收。 [验收回执](../../openspec/changes/standalone-web-im/evidence/local-web-push-window-changed.json)
