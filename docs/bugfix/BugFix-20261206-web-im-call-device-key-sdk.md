# 经 Wire2 发布和读取通话设备公钥

原生 SDK 使用现有 Auth 证书发布当前设备签名的公钥证明。查询核对被请求设备、版本与签名。启用 P2P 的 WASM 绑定源码提供相同接口，保留完整十进制字段和原始字节。

宿主只在当前 SDK 同时提供发布与读取时获得目录。换连接后的调用使用新链接，旧连接上仍在等待的结果被拒绝。候选包的两层预检检查新增的两个导出。 [验收回执](../../openspec/changes/standalone-web-im/evidence/local-web-call-device-key-sdk.json)
