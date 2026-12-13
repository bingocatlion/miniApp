# 通话信令通过设备公钥执行 Auth HPKE

宿主原先需要自行实现 `BrowserCallCipher`。新的适配器使用经过验证的目录公钥和设备私钥句柄，按 RFC 9180 Auth 模式封装 SDP 与 ICE。通话、方向、信令类型和两端密钥版本进入关联数据。公钥不可用或密文验证失败时拒绝处理。

两个浏览器复验了 RFC 密文向量、错误设备和版本、串换通话、篡改与退出保护。聊天工作区使用独立浏览器设备密钥、受控公钥目录与实际 Coturn。正式的自动公钥发布流程和新生成 WASM 仍需联验。 [信令加密回执](../../openspec/changes/standalone-web-im/evidence/local-web-call-signal-hpke.json)
