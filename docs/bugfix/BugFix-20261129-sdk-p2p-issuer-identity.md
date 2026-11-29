# BF-20261129-85 应用 P2P 直连身份

`AppSession::p2p_certificate_identity()` 从当前绑定应用的凭据服务获取设备证书。SDK 将证书回执的应用、账号和设备与已认证 Wire2 通道核对，再从同一配置的 Auth origin 请求 `/.well-known/jwks.json`。公开请求无设备和 OAuth 凭据，禁止重定向，响应限制为 64 KiB。SDK 采用有效的 Ed25519 签名 JWK，核对 `kid` 和证书签名、有效期及已登记的设备签名端口。

原生 `p2p` 提供证书身份；启用 `p2p-iroh` 后可将其交给 Iroh 设备认证传输。每次从应用获取身份时读取当前 JWKS，支持 Auth 同时公布当前和保留的旧公钥。

## 验证

- `should_register_a_certified_p2p_endpoint_from_the_bound_sdk` 使用实际 Auth 签发、PG17 和 WSS。本地 JWKS 夹具验证混合 RSA 与 Ed25519 响应、匿名请求、缺少签发公钥时拒绝及租户停用时返回 9012。
- `should_resume_bound_app_im_after_bearer_loss` 验证两条在线消息和断线后五条离线消息的差量补齐。
- 原生认证 Iroh、旧版 Iroh、服务发现和邮箱回归共 18 项。
