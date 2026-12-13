# BF-20261206-WEB-251 分片附件重试期间取消

预签名分片直传中断后，网页保留已确认的分片检查点。用户在重试读取本地文件期间取消时，SDK 尚未接到这次上传，旧会话未收到取消请求。

网页在读取期间监听取消信号，使用原会话和上传操作找到检查点，再将原文件 ID 和分片会话 ID 交给现有取消入口。读取结束即移除监听。已进入 SDK 的上传由 SDK 处理取消。

新增回归在第二次本地读取挂起时验证取消 RPC，再释放读取结果并核对没有新的上传。Chromium 与 Playwright WebKit 各复验六项受控附件交互。真实网页与网关取消联验仍待新版 WASM 和 Docker 空间。 [验收回执](../../openspec/changes/standalone-web-im/evidence/local-web-attachment-multipart-preparation.json)
