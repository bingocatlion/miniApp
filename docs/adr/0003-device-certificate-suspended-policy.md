---
status: accepted
date: 2026-10-30
contracts: [api/catalog.md, _conventions/ids-time-config.md]
changes: [f3-identity-base, f5-im-p2p-runtime]
---
# ADR-0003 设备证书形态、分发面租户挂起策略、设备挑战错误码

- 状态：已接受（2026-10-30）
- 来源：OpenSpec `f3-identity-base` 的 design D-5、D-6、D-7

## 背景

1. P2P 在 F 运行态可用，需要设备证书做双向认证。DD 只在 `security/threat-model.md` TP-1 给出约束，没有表、方法或签名密钥配置。
2. 租户挂起时，`services/mp-identity.md` §9 让签名中间件直接返回 1301，`security/authn-authz.md` §5 写 3301，而 catalog §6 与 SEQ-11 要求 `launch.check` 返回 200 `allowed=false, reason=suspended`。三处不一致。
3. 设备挑战与设备会话签名失败没有定义错误码。

## 决定

1. 设备证书为无状态签名证书：CBOR 结构 + Ed25519 签名，签名密钥由新配置 `DEVICE_CERT_SIGNING_KEY_REF`（KMS 引用）给出。不建吊销表：校验时按 `device_key_id` 实时检查设备密钥状态、公钥哈希、绑定用户、`mp_user`、`host_app`、`tenants` 状态，任一不符即视为吊销，时限 5 秒。证书随 `oauth.im.credentials` 响应下发（字段 `device_certificate`），P2P 信令携带证书。不新增 HTTP 方法。
2. 分发面租户挂起：签名中间件只记录租户状态，不拒绝；路由声明策略。`dist.launch.check` 返回 200 `allowed=false, reason=suspended`；`dist.manifest.get` 返回 3301 `MiniAppDelisted`（dimina 因此保持本地包，由 launch.check 拒绝启动）；其余分发与授权中心路由返回 1301。
3. 设备挑战过期、已用或签名不符，返回 3411 `OAuthInvalidGrant`，`details.reason ∈ {challenge_invalid, signature_invalid}`（过期与已用合并为 `challenge_invalid`，不泄露区别）。

2026-11-27 补充决定。租户关闭 P2P 时，普通 IM 继续签发连接凭据，响应省略 `device_certificate`。

## 被否决的方案

- 新增 `mp_auth.device_cert` 表与 `oauth.device.cert` 方法：直观但要改 schema 与 catalog，而在线状态校验已满足吊销时限；若将来需要审计，可追加表而不改校验语义。

## 影响的契约

`_conventions/ids-time-config.md` §3（新配置）；`api/catalog.md` §7 `oauth.im.credentials` 响应增加 `device_certificate`；`services/mp-identity.md` §9、`security/authn-authz.md` §5、`services/mp-auth.md` §4 按本 ADR 修订。

## 影响的 change

`f3-identity-base`（D-5、D-6、D-7 即本 ADR）；`f5-im-p2p-runtime`（凭据响应携带证书、信令携带证书）。
