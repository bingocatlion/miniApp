# WebKit 真实 Auth 与 Wire2 联验

指定 WebKit 运行真实身份和设备撤销用例时，原夹具仍启动 Chromium。现在入口检查实际引擎，WebKit 的回环自签证书例外仅用于本轮临时测试上下文。

在线撤销后 WebKit 可能先发出 socket 错误，再关闭 WSS。测试独立等待关闭并核对 `isClosed()`、页面清理、对端连接和显式复登。

Chromium 和 Playwright WebKit 都复用固定 Auth、迁移和独立网关二进制，验证两账号双向中文收发、真实已读、资料查询和撤销。 [双引擎真实链路回执](../../openspec/changes/standalone-web-im/evidence/local-web-real-auth-compatibility.json)

真实静态私聊链接和 Docker 验收入口也已接入显式引擎选择。两个引擎的直接导航均验证参与者恢复和第三账号拒绝，干净 Docker 环境各通过两轮三账号登录、资料查询和私聊。 [双引擎真实链路与 Docker 回执](../../openspec/changes/standalone-web-im/evidence/local-web-dual-engine-docker.json)
