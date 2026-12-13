# BF-20261204-WEB-77 浏览器中继测试过早读取 ICE 统计

## 现象

本机 Coturn 4.19 已监听回环时，测试仍在等待旧版本启动日志。更新就绪条件后，真实浏览器首先触发媒体实现桩的错误。接上媒体后，早期统计读取曾出现 `Missing selected transport (connecting)`。

## 修复与回归

测试等待 Coturn 完成 relay 端口初始化，再逐次等待浏览器统计。只有双方进入 connected，接收端音频和视频的 RTP 字节均大于零，才读取两端所选的 ICE。连接前先投递中继候选，同时验证过期 TURN 凭据、直连 ICE 和含直连候选的 SDP 均被拒绝。挂断后检查两条连接关闭且输入轨道结束。 [可执行验收](../../web/apps/im/scripts/browser-call-relay.test.mjs)

Chromium 和 WebKit 通过。测试使用本地 TURN 及内存信令，覆盖媒体路径和 ICE 边界。生产设备认证、真实 Wire2 信令及离线邮箱的验收见 OpenSpec 5.2。 [中继回执](../../openspec/changes/standalone-web-im/evidence/local-web-call-relay.json)
