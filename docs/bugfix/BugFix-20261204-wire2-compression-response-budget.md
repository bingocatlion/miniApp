# Wire2 下载响应遵守当前解压预算

真实大附件验收使用可高度压缩的普通二进制文件。授权收件方读取完整文件范围时，网关成功压缩了响应，但接收方判定压缩结果超出现有 Wire2 解压预算并关闭连接。Chromium 和 WebKit 的原生探针均复现。

Wire2 发送端在选择压缩结果前使用与解码相同的预算判断。超过预算时按普通未压缩消息发送，接收端仍按既有限制检查。协议单测检查发送结果保留原始字节，双引擎联验核对原收件方可下载完整附件并验证 SHA-256。 [验收回执](../../openspec/changes/standalone-web-im/evidence/local-web-attachment-direct-multipart.json)
