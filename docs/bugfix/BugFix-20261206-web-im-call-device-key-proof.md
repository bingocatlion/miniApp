# 通话公钥绑定现有 Auth 设备签名器

通话用的 X25519 加密公钥和 Auth 的 Ed25519 签名公钥有不同用途。浏览器现可使用现有设备签名器为加密公钥生成版本化证明，绑定 IM 应用、账号、Wire2 设备、Auth 设备引用、密钥版本及过期时间。Rust 复用已核验证书校验签名及期限。

固定向量在 Chromium、Playwright WebKit 和 Rust 中逐字节匹配。使用另一设备、另一签名公钥、过期证明或被修改的加密公钥均被拒绝。网关公钥发布、读回与版本撤销继续单独验收。 [公钥证明回执](../../openspec/changes/standalone-web-im/evidence/local-web-call-device-key-proof.json)
