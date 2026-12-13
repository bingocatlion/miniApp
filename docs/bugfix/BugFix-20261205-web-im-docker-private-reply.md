# BF-20261205-WEB-147 Docker 网页私聊回复验收

原矩阵已覆盖私聊文本与普通群回复，网页直接发送私聊回复仍走独立的本机服务。回归确认 Compose 没有把十进制首序号传给私有运行时。

将本机和 Docker 的网页回复流程合用。独立回复轮在浏览器登录前写入三个高位用户标识及私聊起始序号。完整用例核对原消息和回复的准确序号、浏览器跳转与已读，以及 PostgreSQL 中原消息的回复计数和注解位置。

Chromium 和 Playwright WebKit 各在一个干净 Docker 项目中验证原消息发送、收件及真实已读，页面和 PostgreSQL 的首序号均为 `9007199254741001`。两轮资源均已回收。冻结 WASM 缺少 `queueWire2TextReply`，完整回复场景在启动前退出。 [验收回执](../../openspec/changes/standalone-web-im/evidence/local-web-docker-private-reply.json)
