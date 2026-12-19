# mp-auth 授权中心（OAuth 2.0 / OIDC）与开放 API 鉴权

> 权威级别：服务端模块设计（第 4 级）。表 `db/schema.md` §10（`mp_auth`）；状态机 `db/state-machines.md` §7；接口 `api/catalog.md` §6（`code2session`、`host_sessions`、`device:register`）、§7（`/oauth2`、`/.well-known`）、§8（`/v1/open`）；错误码 3410–3418 及 OAuth 映射；决策 D12（宿主映射 / 平台原生二选一）、D13（verifier 随 code 交给小程序 JS，SDK 留 60s 副本）。架构 §V、§Y。来源：表设计 [参: agent-base 设计稿 `0017_host_identity_delta`、`0018_console_sign_in`（`authorization_code`、`access_token`、`refresh_family`、`device_key`、`mfa_challenge`、`sign_in_throttle`）]；口令与限流 [搬: `crates/backend/src/services/auth.rs` `hash_password`、登录限流器]。其余 [新]。

## 1. 职责

每租户 issuer 的授权服务器：发现 / JWKS、设备会话、authorize + consent、授权码（PKCE S256）、token 端点（三种 grant、三种客户端认证）、introspect / revoke / userinfo、平台原生账号、撤销链、签名密钥轮换、scope 目录；为 `/v1/open` 提供 `OAuthBearer` + `Scope` 中间件。

## 2. 模块树

```text
mp-auth/src/
  issuer.rs        IssuerResolver：Host → tenant → issuer URL
  discovery.rs     openid-configuration、jwks.json
  device.rs        DeviceSessionService（challenge / device token）
  authorize.rs     AuthorizeService（§5）
  consent.rs       ConsentService（§6）
  token.rs         TokenService（§7）+ client_auth.rs（§8）
  formats.rs       mpat_/mprt_/mpdv_ 生成、hash、id_token 构造（§9）
  introspect.rs、revoke.rs、userinfo.rs
  native.rs        NativeAccountService（§11）
  revocation.rs    RevocationChain（§10）+ oauth_revocation worker
  keys.rs          SigningKeyService（§12，KMS）
  scopes.rs        ScopeCatalog（§13）
  middleware/{oauth_client_auth.rs, device_session.rs, oauth_bearer.rs, scope.rs}
```

## 3. Issuer 与发现

- issuer：租户激活的 `tenant_domain(kind=auth_issuer)` → `https://{domain}`；否则 `https://auth.{tenant_ref}.{PLATFORM_AUTH_BASE_DOMAIN}`（架构 §P28）。请求 `Host` 头经 `IssuerResolver` 映射到租户（Redis 缓存 5 分钟）；未知 Host → 404。
- `GET /.well-known/openid-configuration`（`Cache-Control: max-age=300`）：`issuer`、`authorization_endpoint`（`{issuer}/oauth2/authorize`，注：非浏览器端点，SDK 原生调用）、`token_endpoint`、`introspection_endpoint`、`revocation_endpoint`、`userinfo_endpoint`、`jwks_uri`、`scopes_supported`（scope_catalog 减去租户 `disabled_scopes`）、`response_types_supported:["code"]`、`grant_types_supported:["authorization_code","refresh_token","client_credentials"]`、`code_challenge_methods_supported:["S256"]`、`token_endpoint_auth_methods_supported`（`auth_tier=enterprise` 时含 `private_key_jwt`）、`id_token_signing_alg_values_supported:["RS256"]`、`subject_types_supported:["pairwise"]`。
- `GET /.well-known/jwks.json`：本租户 `signing_key` 中 `state ∈ {next, current}` 及 7 天内 `retired` 的 `public_jwk`。租户无专属密钥时使用平台共享密钥（`signing_key.tenant_id IS NULL`），`auth_tier=enterprise` 租户可生成专属密钥。

SDK 和 IM 服务按 `kid` 从上述 JWKS 的 `keys` 数组读取平台设备证书公钥，设备证书旧公钥在轮换后保留满 24 小时。每个 issuer 使用自身可用的 OAuth RSA 公钥，并加入同一组平台设备证书公钥。可用 `curl -fsS https://auth.example.com/.well-known/jwks.json` 查询已激活 issuer。

## 4. 设备会话

SDK 首次启动 `dist.device:register`（`mp-dist.md` §10）登记 Ed25519 公钥。获取设备会话：

1. `oauth.device.challenge`：`POST /oauth2/device:challenge{device_key_ref}`（Host 头签名；`device_key_ref` 为 `dist.device.register` 的返回值）→ `{challenge(base64url 32B), expires_in:60}`（Redis `mp:devch:{challenge}` 存 `device_key_id`）。
2. `oauth.device.session`：`POST /oauth2/device:session{device_key_ref, challenge, signature=base64url(Ed25519(priv, challenge ‖ issuer)), host_user_token?}`（Host 头签名） → 校验签名、nonce 一次性；若带 `host_user_token`（宿主映射）→ 查 `host_session` 有效 → `device_key.user_id = host_session.user_id`；未带 `host_user_token` 时 `user_id` 取 `device_key.user_id`（原生账号登录后已绑定）；签发 `device_session = "mpdv_" + base64url(32B)`，存 `mp_auth.device_session(token_hash, device_key_id, user_id, host_session_id, expires_at=now+24h)`（schema §10）；返回 `{device_session, expires_in, user_ref?}`。24h 到期后 SDK 用设备私钥静默重新 challenge，无需用户参与。
3. 之后 `/oauth2/authorize`、`:consent`、`native:*`、`session.*` 带 `Authorization: Device mpdv_…`；`DeviceSession` 中间件解析出 `{tenant_id, device_key_id, user_id?}`；`device_session.revoked_at` 非空或 `device_key.state=revoked` → `OAuthTokenRevoked`；宿主映射用户的会话还要求 `host_session` 未过期（`host_session_id` 关联）。

设备挑战使用已验签的租户和宿主向 PostgreSQL 确认设备仍处于 active，再以 Redis `SET NX EX` 写入 60 秒挑战。无效引用、其他宿主的设备及已吊销设备均返回 3400 `device_unknown`。认证进程选用 `redis-cache` 构建，并配置 `CACHE_BACKEND=redis`、`REDIS_URL` 及宿主签名密钥引用。Redis 写入失败时返回 1003。

会话签名输入是 challenge 解码后的 32 字节与 HTTPS issuer UTF-8 字节的直接拼接。例如，平台域为 `example.test` 且租户引用为 `mp_tnt_example` 时，请求 Host 为 auth.mp_tnt_example.example.test，设备私钥签名的后缀为 `https://auth.mp_tnt_example.example.test`。平台域可通过 `PLATFORM_AUTH_BASE_DOMAIN` 或 `APP__OAUTH__PLATFORM_AUTH_BASE_DOMAIN` 配置。激活自定义授权域的租户使用其匹配的域名。

兑换时通过 Redis 7 的 `PEXPIRETIME` 与 `GET` 在同一脚本内读取挑战截止时刻和设备绑定。认证进程使用注入时钟核对到期边界。签名验证成功后在 Redis 原子比较设备绑定并删除匹配的记录，复核截止时间后才在设备锁下签发。已消费、无截止时刻、过期或绑定已变更的挑战返回 3411 `challenge_invalid`，签名不匹配返回 3411 `signature_invalid`。

携带 `mphu_` 时，在同一租户事务内校验已签名的当前宿主、宿主会话的到期时间和对应用户，验证设备数限制后提交新绑定和会话。无效宿主令牌返回 3414，第 11 台设备触及默认上限时返回 1206。已绑定设备可以用有效的当前关联不带宿主令牌续期。

`DeviceKeyRepository::register` 接收已认证的 `DeviceScope`、设备摘要、公钥和已校验的元数据。它在租户事务内确认宿主有效，并按 `(host_app_id, device_hash)` 原子登记。同公钥登记复用设备 ID，元数据按观察时间更新。不同公钥进入独立的替换及撤销流程。

`DeviceSessionRepository::issue` 在设备行锁下复核已验签的公钥和宿主范围。24 小时会话按 `created_at` 进入 UTC 日分区，写入 `mpdv_` 的 SHA-256 摘要与验签所得的 Host Key 环境。外层事务提交后才把原令牌交给客户端。`lookup` 由 `mp_auth.resolve_device_session` 按单一摘要查找当前身份，检查设备、用户及绑定宿主会话的有效状态。存量会话的环境为空，需重新签发才能用于 sandbox 授权。 [ADR-0011](../../adr/0011-device-session-host-key-environment.md)

`GET /oauth2/session` 由认证进程提供。设备会话鉴权检查唯一的 `Authorization: Device …` 请求头，并从 PostgreSQL 当前状态注入会话上下文。吊销或过期的会话返回 3414。成功响应包含 `device_key_ref` 和 UTC 的 `expires_at`，已绑定用户时还包含 `mp_usr_` 格式的 `user_ref`。响应设置 `Cache-Control: no-store`。

OAuth 会话验证和 IM 凭据兑换使用同一设备会话验证器。启用 Redis 时，按设备会话凭据的 SHA-256 摘要保存正绑定，逻辑键为 `mp:dv:{hash}`。有效期最多 60 秒，且受会话自身截止时间约束。命中时通过 `mp_auth.confirm_device_session` 核对实时会话及其租户、宿主、设备和用户绑定。失配的值经比较后删除，冷查询沿用现有鉴权和错误码。设备换钥在提交后同步删除相应会话键，回滚保留已有绑定。

```sh
curl -H "Authorization: Device ${DEVICE_SESSION}" "${AUTH_ORIGIN}/oauth2/session"
```

`DeviceRevocationService::revoke` 将设备与其 R4 凭据在同一事务中失效，并写入一条已完成的撤销任务。事务提交后按实际撤销的未过期凭据摘要清除共享缓存。返回值表示本次是否将目标设备置为已吊销。调用方提供已认证的租户和宿主范围。需要参与调用方外层事务的数据库操作由 `DeviceKeyRepository::revoke` 提供。

```rust,ignore
let device_revocations = DeviceRevocationService::new(auth_pool, clock)
    .with_redis(cache_client, metrics);
let revoked = device_revocations.revoke(verified_device_scope, device_key_id).await?;
```

### 租户派生密钥

在设备注册、用户映射和 IM 凭据流程中，调用 `TenantKeyService::get_or_init` 取得已认证租户的 32 字节派生密钥。服务使用配置中的 KMS 引用，把信封保存到 `public.tenants` 的 `tenant_key_enc` 列。迁移 `0032_tenant_derivation_key` 为 `mp_auth_app` 提供限定租户范围的一次性写入，并保护已有密钥。跨进程首次请求读取同一个持久化结果。

```rust,ignore
let tenant_key = tenant_keys.get_or_init(verified_tenant_id).await?;
let derivation_key: &[u8; 32] = tenant_key.expose();
```

`expose` 在计算派生值时读取密钥。调试和显示输出使用脱敏占位符。进程内缓存合并同租户的并发请求。

### 设备证书编码

设备证书用 CBOR map 承载公开引用、16 字节序列号、设备公钥、UTC 秒级有效期和签发密钥 ID。外层 CBOR 封装原载荷和 Ed25519 签名，以无填充 base64url 传输。验签使用带用途前缀的原载荷字节。 [设备证书 ADR](../../adr/0003-device-certificate-suspended-policy.md)

每次签发通过现有 Prometheus 指标入口增加一次 `mp_device_cert_issued_total`。`result` 可取 `ok`、`denied` 或 `error`，依次对应成功、权限或凭据拒绝、依赖不可用。签发过程只记录指标，无逐证书审计行。

服务端可将已验签的证书交给 `DeviceCertificateStatusService::status`。它在租户范围内查询签名绑定、当前状态与相关撤销记录。查询到 `revoked` 时增加 `mp_device_cert_revoked_hits_total`。R5 后同一用户重新绑定也只能使用新证书。独立证书签发若遇到同秒绑定冲突，仍返回可重试的 1003。

`oauth.im.credentials` 的内部签发遇到同秒绑定冲突时，最多等到当前 UTC 秒结束，再按实际时刻重新核对本轮设备凭据、已验签的公钥、账号绑定和证书状态。确认通过后才签发。授权仍失效时沿用现有拒绝，仍有同秒冲突或者时钟没有可靠前进时返回 1003。签名或依赖出错沿用原错误路径。

状态查询结果最多缓存 5 秒。服务装配可用 `DeviceCertificateStatusService::new(primary_pool, clock).with_read_replica(standby_pool)` 注入同源物理副本。缓存刷新时，副本回放进度达到主库采样位置才用于此次查询。副本落后时由主库返回当前状态。

```rust,ignore
let certificate = SignedDeviceCertificate::decode(wire)?;
let kid = &certificate.payload.claims().kid;
let signed_bytes = certificate.payload.signing_input();
```

校验方按 `kid` 选择验证公钥，成功验签后才使用证书中的设备和用户声明。

`DeviceCertificateService::issue` 使用同一 PostgreSQL 快照验证设备会话、设备公钥和租户的 P2P 策略。未绑定用户返回 1103，禁用 `p2p` 时附 `reason=p2p_disabled`，失效设备会话返回 3414。证书有效期受设备会话、关联宿主会话和 24 小时三项上限约束。

```rust,ignore
let certificate = issuer.issue(device_session_token).await?;
```

签名提供者持有专用 Ed25519 密钥。服务用对应公钥生成 `kid`，并在返回证书前复核签名与公钥是否匹配。签发实现只读取公开引用所需的授权记录。

本地签发通过配置加载。将 `KMS_BACKEND` 设为 `local`，给 `DEVICE_CERT_SIGNING_KEY_REF` 传入 `local:/secure/development-device-certificate.key`，再以 `config.kms.open_device_certificate_key("development")` 打开签名能力。单独的签名文件包含恰好 32 字节种子。`APP__KMS__DEVICE_CERT_SIGNING_KEY_REF` 可覆盖该引用。

预发可配置 `KMS_BACKEND=vault` 与 `DEVICE_CERT_SIGNING_KEY_REF=vault:im-device-cert#1`。Auth 启动时读取指定版本的 Ed25519 公钥，签发时让 Transit 对原始证书载荷签名，并用同一公钥复核。例如 Vault 新增版本 2 后，配置仍指向版本 1 的 Auth 继续签发版本 1。验证方通过公钥对应的 `kid` 识别证书。 [Vault 部署示例](../ops/deployment.md#vault-transit)

离线验证用受信任的签发公钥检查 `kid`、签名、有效期及双方租户和宿主。握手可用验证后的设备公钥核对挑战签名。

```rust,ignore
let checked = certificate.verify(&trusted_issuer_key, tenant_ref, host_ref, now_unix_s)?;
checked.verify_possession(challenge, &device_signature)?;
```

`mp_kernel::device_certificate` 暴露公共验签接口。Rust 调用方用 `SignedDeviceCertificate::decode` 解析传输格式，以 `payload.claims().kid` 从平台 JWKS 选择可信公钥，再用 `verify` 校验签名、时间窗、租户和宿主。`VerifiedDeviceCertificate::verify_possession` 校验设备持钥证明，`DeviceCertificateStatusService::status` 从服务端返回最新在线状态。共享样本给出校验时钟、平台公钥、目标租户与宿主、端点签名，以及有效、过期、跨宿主、签名被篡改四份证书。样本来自固定测试材料。 [证书契约样本](../../contracts/fixtures/device-certificate-vectors.json)

显式轮换通过 `DeviceCertificateKeyRepository::activate` 保存当前验证公钥，旧公钥记录退役时间。`verification_keys` 提供当前公钥和退役后 24 小时内的旧公钥。每个公钥可通过 `public_jwk` 转成适合发布的 OKP JWK，包含 `kid`、`crv`、`x` 和签名用途。`alg` 使用 `Ed25519`。 [RFC 9864](https://www.rfc-editor.org/rfc/rfc9864.html#section-2.2)

## 5. Authorize（`POST /oauth2/authorize`）

请求 `{client_id, scope, code_challenge, code_challenge_method:'S256', nonce?, state?, prompt?:'none', redirect_uri?}`。

1. 客户端：`oauth_client WHERE client_id`（同租户，RLS）；不存在 → `OAuthInvalidClient`；`miniapp.state ≠ active` 或 `listing ∈ {*_offline}` → `OAuthInvalidClient{reason:"app_unavailable"}`；sandbox 客户端只允许 `host_app_key.environment=sandbox` 的设备会话（设备会话记录其 host key 环境）。
2. PKCE：`code_challenge_method` 必须 `S256`（拒绝 `plain` 与缺省 → `OAuthInvalidGrant` 3411 `details.reason="pkce_method"`，防降级）；`code_challenge` 匹配 `^[A-Za-z0-9_-]{43}$`。
3. `redirect_uri`：可选；若提供必须**精确等于** `oauth_client.redirect_uris` 之一（字符串全等，不做前缀 / 通配匹配），否则 `OAuthRedirectMismatch`（3417）。SDK 流不使用重定向，code 直接返回给 SDK。
4. 用户：设备会话无 `user_id` → 返回 `{status:"login_required", user_source}`（宿主映射：SDK 回调宿主取 host token；原生：SDK 弹登录 UI，§11）。`mp_user.state ≠ active` → `UserDisabled`。
5. scope 计算：
   ```text
   requested = parse(scope) 去重
   invalid   = requested − scope_catalog − 租户 disabled_scopes − {s | min_auth_tier(s) > plan.auth_tier}
   if invalid ≠ ∅ → OAuthInvalidScope(details.scopes=invalid)
   not_approved = requested − miniapp.approved_scopes − {openid}   → 同上 invalid_scope（运行期超范围）
   silent    = {s ∈ requested | consent_required(s) = false}           // openid, unionid
   granted   = consent(user, miniapp).scopes（未撤销）
   reconfirm = {s ∈ requested | reconfirm_each_time(s)}               // phone, email
   need      = (requested − granted − silent) ∪ (reconfirm ∩ requested)
   ```
6. `need = ∅` → 直接签发 code（§5.8）。`need ≠ ∅` 且 `prompt=none` → `OAuthConsentRequired`（3413，`details.scopes=need`）。否则生成 `consent_ref = base64url(16B)`，Redis `mp:consent:{consent_ref}` 存 `{tenant, client_id, user_id, device_key_id, requested, need, code_challenge, nonce, redirect_uri}` TTL 10 分钟，返回 `{status:"consent_required", consent:{scopes:[{scope,title,description}]（按设备语言）, app:{name, icon}}, consent_ref}`。
7. 审计不写（高频），计数指标。
8. 签发 code：`code = "mpac_" + base64url(32B)`（`ids-time-config.md` §1 前缀）；`authorization_code(code_hash=sha256(code), user_id, client_id, device_key_id, scopes=requested ∩ (granted ∪ silent ∪ 本次同意), code_challenge, nonce, expires_at=now+60s)`；返回 `{status:"code", code, expires_in:60}`。

### SDK 公共子客户端的静默授权

宿主 SDK 以当前设备会话为规范小程序 ID 派生 `<app_id>.sdk`。Auth 核对同租户的活跃小程序、已批准宿主绑定、scope 目录和租户策略。已有同意覆盖请求时，Auth 在同一 SQL 语句中完成资格核对和授权码写入，只保留授权码的 SHA-256 摘要。未绑定用户时回传 `login_required` 和宿主的 `user_source`。需要同意时返回 3413，并给出待同意的 scope。

```http
POST /oauth2/authorize HTTP/1.1
Authorization: Device <current-device-session>
Content-Type: application/json

{
  "client_id": "mp_app_01K99YKXYVF3ER0CQ2VP4SH0ZZ.sdk",
  "scope": "im.session",
  "prompt": "none",
  "code_challenge_method": "S256",
  "code_challenge": "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
}
```

SDK 为每次授权生成独立的 PKCE verifier，在兑换时提交 verifier 原值。授权响应携带 `Cache-Control: no-store`。生产更新在数据库应用最新版 `db/roles.sql` 后启动 Auth 进程，读取范围由列级权限和租户 RLS 共同约束。

### 开发者客户端授权入口

`<app_id>` 和 `<app_id>.sandbox` 按同租户的 OAuth 客户端登记核对。sandbox 客户端要求当前会话的 Host Key 签发环境为 `sandbox`。Auth 在同一租户事务内校验宿主绑定、scope 和精确回调地址，直接发码时记录真实客户端及回调地址。

需要用户同意且请求没有指定 `prompt=none` 时，授权入口把租户、用户、设备、客户端、scope、PKCE challenge 和回调地址绑定到同一个 Redis 引用。记录有效期为 10 分钟，返回按请求语言选取的同意文案。`prompt=none` 需要同意时返回 3413。启用 Redis 的 Auth 进程提供同意决策端点。

## 6. Consent（`POST /oauth2/authorize:consent`）

`{consent_ref, granted_scopes[], decision}`：

1. 读取 Redis `mp:consent:{ref}`，核对当前设备会话的租户、`device_key_id` 和 `user_id`。绑定匹配后，原子比较已核验的记录并删除。记录不存在、已变更或已被消费时返回 `OAuthInvalidGrant{reason:"consent_expired"}`。绑定不匹配时保留记录。
2. `decision=deny` → 返回 `{status:"denied"}`，不写库（SDK 向小程序 JS 返回 `access_denied`）。
3. `granted_scopes ⊆ need`（用户可部分同意；`openid` 总是隐含）。`reconfirm` 类 scope 只对本次 code 有效，**不**写入持久 consent。
4. `consent` upsert（`UNIQUE(user_id, miniapp_id)`）：`scopes = granted ∪ (granted_scopes − reconfirm)`，`revoked_at = NULL`，`granted_at = now`（新增 scope 时）；首次授权 → webhook `user.authorized{openid, scopes}`；analytics `ConsentGranted`。
5. 签发 code（§5.8），`scopes = (requested ∩ (consent.scopes ∪ silent)) ∪ (granted_scopes ∩ reconfirm)`。返回 `{status:"code", code, expires_in:60, granted_scopes:scopes}`。SDK 用响应中的实际 scope 构造桥接结果。

批准时以当前会话、客户端、宿主、小程序与租户策略重新计算 scope。若出现先前界面未展示的待同意项，或此前核验的授权条件失效，当前请求返回 3411，宿主需重新发起 authorize。提交界面未展示的 scope 时返回 3412，并保留同意引用供宿主提交有效选择。并发批准从数据库当前行合并持久授权范围。

首次插入同意记录时，为该小程序已订阅且启用的生产与 sandbox 客户端分别写入 `user.authorized`。事件的数据取持久配对 OpenID 和本次授权码的实际 scope。租户派生密钥沿用 Auth 的 `tenant_key_wrap_ref`，在 SQL 事务外加载。密钥加载后再次核对授权，在同一个租户事务提交同意记录、OpenID 映射、授权码、`ConsentGranted` 和 webhook 待投递记录。事务失败后由宿主重新发起授权。

## 7. Token 端点（`POST /oauth2/token`，form）

客户端认证（§8）先于 grant 处理；每客户端限流 300 rpm。

**authorization_code**：`code, code_verifier, redirect_uri?`
1. `SELECT … FROM authorization_code WHERE code_hash = sha256(code) FOR UPDATE`；不存在 → 3411。
2. `client_id` 必须等于认证客户端；`state=consumed` → **重放**：3411，并把该 code 产生的 refresh family（`refresh_family.origin_code_id = code.id`，schema §10）整族吊销、相关 access token 吊销（state-machines §7 SEQ-01）；`expires_at < now` → `state=expired`，3411。
3. PKCE：`base64url(sha256(code_verifier)) == code_challenge`（常量时间）；verifier 长度 43–128、字符集 `[A-Za-z0-9-._~]`；失败 → 3411 `reason:"pkce_mismatch"`，**code 同时作废**（`state=consumed`），防止对同一 code 暴力尝试。
4. `redirect_uri`：authorize 时提供过则必须相同，否则 3417。authorize 时的 `redirect_uri` 写入 `authorization_code.redirect_uri`，兑换时逐字比对。
5. `state=consumed, consumed_at=now`。
6. 签发：access token（`kind=user`, scopes, 15min）；若 scopes 含 `offline_access`：`refresh_family(user, client, device_key_id, generation=0, absolute_expires_at=now+90d, origin_code_id)` + `refresh_token(generation=0, expires_at=now+30d)`；含 `openid` → id_token（§9）。
7. 更新 `consent.last_used_at`；analytics `TokenIssued{grant}`。

Auth 对开发者授权码支持 `client_secret_basic` 和 `client_secret_post`。请求的 Host 按现有 OAuth issuer 规则解析到租户，客户端按登记的认证方式校验 Argon2 密钥。客户端认证和限流先于授权码处理。SDK 的 `Authorization: Device` 使用同一路径上的设备凭据路由。

兑换以认证客户端和租户为键锁定授权码，用常量时间比较 S256 challenge，并核对原回调地址。成功后在同一事务写入哈希访问令牌、可选首代刷新族、同意使用时间和 `TokenIssued`。失败的 PKCE 令授权码失效。同客户端重放会撤销原授权码关联的令牌。`openid` 兑换按 §9 签发 RS256 `id_token`。

**refresh_token**：`refresh_token, scope?`
1. `refresh_token WHERE token_hash` → family；family `revoked` → `OAuthTokenRevoked`（3414）；family 的 `client_id` 与认证客户端不符 → `OAuthInvalidGrant`。
2. **重用检测**：`refresh_token.used_at IS NOT NULL` 或 `generation < family.generation` → 整族 `revoked(reason='reuse')`、该族全部 access_token `revoked_at=now`；webhook `authorization.revoked{reason:"refresh_reuse"}`；返回 `OAuthRefreshReuse`（3415）。不设并发宽限期（安全优先）：SDK 与 `@mp/server-sdk` 必须单飞刷新，文档明确要求。
3. 过期：`expires_at < now` 或 `family.absolute_expires_at < now` → 3411。
4. consent 校验：consent 已撤销或 scope 被禁用 → 3414。`scope` 参数只能缩小。
5. 轮换（同事务，`SELECT family FOR UPDATE`）：旧 token `used_at=now`；`generation += 1`；新 refresh `expires_at = min(now+30d, absolute_expires_at)`（滑动）；新 access token；id_token 仅当原授权含 `openid` 且请求 scope 含 `openid`。

机密客户端的当前范围存于 `refresh_family.developer_scopes`。首次兑换仅保留可续期的范围，每次确认的 scope 只用于该次授权码。后续省略 `scope` 时沿用当前范围。即使缩小的访问令牌范围已去掉 `offline_access`，轮换仍会检查该授权、当前同意、租户策略、用户、设备和小程序状态。刷新和访问令牌的到期时间均不超过刷新族的绝对到期时间。重用撤销和通知入队在同一租户事务提交。

SDK 和机密客户端令牌入口共用撤销写入。授权码重放从该授权码实际撤销的访问令牌中提取未过期摘要，刷新令牌重用从实际撤销的刷新族令牌中提取摘要。数据库提交后删除对应的 `mp:at:{hash}` 键，再返回原有的 OAuth 错误。事务或通知入队失败时保留缓存。

迁移 0058 从来源匹配的已消费授权码回填存量首代机密刷新族。滚动升级期间，旧实例新写入的首代刷新族可按同一条件恢复范围。回滚迁移会撤销已轮换的机密刷新族及其访问令牌，避免重新应用后恢复旧范围。

**SDK 公开子客户端（`oauth.token.device`）**：`client_id = <app_id>.sdk`，不建 `oauth_client` 行（schema §10 注释：服务端派生），以 `Authorization: Device mpdv_…` 代替客户端认证。
1. SDK 需要用户令牌时，为 `client_id=<app_id>.sdk` 单独发起一次静默 authorize。SDK 专用 code 与开发者服务器接收的 code 各自绑定独立的 PKCE verifier，分别只可兑换一次。`need=∅` 时静默授权直接返回 code。
2. 校验同 authorization_code grant（PKCE 必须，`code.client_id` 必须是 `.sdk` 子客户端，`device_key_id` 必须等于设备会话的设备）。
3. 签发用户 `mpat_`（scope ⊆ 同意范围，`access_token.client_id = <app_id>.sdk`）；refresh family 绑定 `device_key_id`；不签发 id_token。SDK 只把该 token 附在发往 `allowed_domains.request` 白名单的请求上（`OAuthDomainNotAllowed` 3416 由 SDK 本地拦截）。
4. 与开发者服务器的机密客户端 token 族互相独立；撤销链按 `miniapp_id` 同时覆盖两者（`client_id ∈ {app_id, app_id.sandbox, app_id.sdk}`）。

```http
POST /oauth2/token HTTP/1.1
Authorization: Device <current-device-session>
Content-Type: application/x-www-form-urlencoded

client_id=mp_app_01K99YKXYVF3ER0CQ2VP4SH0ZZ.sdk&grant_type=authorization_code&code=<code>&code_verifier=<verifier>
```

设备兑换的成功体直接包含 `access_token`、`token_type`、`expires_in` 和 `scope`。批准的 scope 含 `offline_access` 时，同时签发 `refresh_token`。兑换持有授权码行锁，检查时钟和当前设备、宿主、同意与 scope 政策。只有同一设备、用户和 SDK 客户端的重放会触发原授权码关联令牌的吊销，访问令牌通过迁移 0055 保存授权码引用。

SDK 轮换向同一路径提交 `grant_type=refresh_token&client_id=<app_id>.sdk&refresh_token=<mprt_>`，并在 `Authorization: Device` 提交当前设备会话。可选 `scope` 只可缩小当前刷新族的范围，后续轮换沿用缩小后的 scope。轮换及访问令牌有效期均受刷新族的绝对到期时间限制。新旧凭据、代数、同意使用记录和事件在同一事务提交。同一设备重用旧凭据时返回 3415，并为订阅的小程序客户端入队 `authorization.revoked`。

兑换和刷新共用已认证客户端的 300 次每分钟窗口。限流返回 OAuth `slow_down` 与 `Retry-After`。SDK 客户端范围按租户隔离。迁移 0056 从已有授权码恢复首代刷新族的范围。若执行迁移回滚，已轮换的 SDK 刷新族和关联访问令牌会吊销，避免重新应用后恢复旧范围。

**client_credentials**：`scope`
1. 只允许机密客户端；`oauth_client.ip_allowlist` 非空时来源 IP 必须命中（`X-Forwarded-For` 仅在 `TRUSTED_PROXIES` 配置的代理后取）。
2. scope ⊆ `approved_scopes ∩ CLIENT_GRANTABLE`；`CLIENT_GRANTABLE` 为代码常量 `{openid, phone, file.read, file.write, im.session}`（分别服务 `open.users.get`、`open.users.phone`、`open.files.*`、`open.im.messages.send` / `open.notify.send`；不在 `scope_catalog` 加列）；签发 `access_token(kind=client, user_id=NULL, 1h)`；无 refresh、无 id_token。

响应：`{access_token, token_type:"Bearer", expires_in, refresh_token?, id_token?, scope}`；头 `Cache-Control: no-store`、`Pragma: no-cache`。错误：RFC 6749 字段 + `code` + `request_id`（api-conventions §2）。

## 8. 客户端认证（`OAuthClientAuth` 中间件）

| 方法 | 校验 |
|---|---|
| `client_secret_basic` | `Authorization: Basic base64(client_id:secret)`（client_id、secret 先 URL 解码）；argon2 校验 `oauth_client.secret_hash`（Redis 正缓存 5 分钟，键含 sha256(secret)） |
| `client_secret_post` | form `client_id`、`client_secret` |
| `private_key_jwt` | form `client_assertion_type=urn:ietf:params:oauth:client-assertion-type:jwt-bearer`、`client_assertion`：JWT `iss=sub=client_id`、`aud ∈ {token_endpoint, issuer}`、`exp ≤ now+5min`、`jti` 唯一（Redis `SET NX` 至 exp）；按 `oauth_client.jwks` 的 `kid` 验签（RS256 / ES256）；仅 `auth_tier=enterprise` |

使用的方法必须等于 `oauth_client.token_endpoint_auth_method`，否则 `OAuthInvalidClient`。缺认证 → `OAuthClientAuthRequired`（3418，`WWW-Authenticate: Basic`）。introspect / revoke 同样要求客户端认证，且只能操作本客户端签发的 token。

## 9. Token 格式

| token | 格式 | 存储 | TTL |
|---|---|---|---|
| access | `mpat_` + base64url(32 字节 CSPRNG) | `access_token.token_hash = sha256(全串)` | user 15min / client 1h |
| device session | `mpdv_` + base64url(32B) | `device_session.token_hash` | 24h |
| refresh | `mprt_` + base64url(32B) | `refresh_token.token_hash` | 30d 滑动，90d 上限 |
| code | `mpac_` + base64url(32B) | `authorization_code.code_hash` | 60s |
| id_token | JWT RS256，`kid` = current | 不存 | 15min |

id_token claims：`iss`、`sub`（= openid，pairwise per miniapp）、`aud`（= client_id）、`exp`、`iat`、`auth_time`（设备会话建立时间）、`nonce`（authorize 提供时）、`azp`（= client_id）、`at_hash`（access token 左半 SHA-256 base64url）、`tenant`（tenant_ref）、`unionid`（scope 含 `unionid`）、`name`/`picture`/`locale`（scope 含 `profile`）。`phone_number`、`email` 不进 id_token，只经 userinfo / `open.users.phone`。

迁移 0059 将已校验设备会话的建立时间写入开发者授权码，并在首代刷新族保留。同一刷新族签发的身份令牌沿用原始 `auth_time`，省略授权请求的 `nonce`。较早且缺少认证时间的 OpenID 授权码需重新授权。

签发使用 JWKS 所发布的当前 RS256 密钥。租户可用的密钥集优先于平台共享密钥。生产 Vault signer 按 `signing_key.kms_ref` 中的 `vault:<name>#<version>` 签名。开发环境可用 `OAUTH_SIGNING_KEY_REF=local:<pem-path>` 读取已明确配置的 RSA PEM，并要求同一引用登记到 `signing_key`。签名后以公开坐标验签，再复查当前签名密钥及授权码或刷新族。KMS 在令牌事务外运行，失败时凭据保持原状态。

openid / unionid 派生（`ids-time-config.md` §1）：`openid = "o_" + base32(HMAC-SHA256(tenant_key, "oid\0" ‖ user_id ‖ miniapp_id))[..26]`，首次使用时写 `openid_mapping`（反查用）；`unionid` 同理以 `org_id`。

`SubjectMappingRepository::get_or_create` 在租户事务内校验终端用户与目标小程序或组织的归属。首次写入后，并发调用和后续重试都读取已保存的值。`lookup_user` 需要同一租户、目标和已保存的标识，才能返回仍处于 active 状态的用户。

例如，用户 U 在同一组织的应用 A 和 B 授权，两次调用 A 得到相同的 OpenID。B 得到自己的 OpenID，两个应用在拥有 `unionid` scope 时可读取同一个 UnionID。把 A 的 OpenID 用在 B 的反查中会返回空结果。

验证（`OAuthBearer` 中间件与 introspect）：`sha256(token)` 查 `access_token`（Redis 缓存正结果至 `min(exp, 60s)`，键 `mp:at:{hash}`）；`revoked_at IS NOT NULL` 或过期 → 3414 / 1101。**撤销永不缓存**：撤销操作同步 `DEL mp:at:{hash}`（族撤销时逐个删除该族 hash，族规模小）。

已挂载的 UserInfo 方法在 `mp:at:{hash}` 写入通过鉴权的租户及到期时间。缓存命中仍要核对当前签发域和授权状态。完整资料查询基于实时 scope，审计成功后才返回需披露的字段。R1 两个撤销入口提交后按实际撤销摘要删键，控制台幂等回执继续保存原响应形状。

## 10. 撤销链

```rust
pub enum RevocationCause {
    ConsentRevoked { user_id: Uuid, miniapp_id: Uuid },          // R1 用户 / 租户撤销单个授权
    UserBannedOrDeleted { user_id: Uuid },                        // R2
    MiniAppSuspended { miniapp_id: Uuid },                        // R3（含组织封禁级联）
    DeviceRevoked { device_key_id: Uuid },                        // R4
    HostSessionRevoked { host_app_id: Uuid, user_id: Uuid },      // R5
    TenantScopeDisabled { tenant_id: Uuid, scope: String },       // R6
    TenantSuspended { tenant_id: Uuid },                          // R7
    HostAppSuspended { host_app_id: Uuid },                       // R8 宿主 App 封禁
}
```

执行：调用方在**自身事务内**写 `mp_auth.revocation_job(tenant_id, reason, scope jsonb, state='pending')`（schema §11；`reason` = 原因码如 `consent_revoked`、`miniapp_suspended`，`scope` = 枚举的字段）；R1、R2、R4、R5 在同事务内同步执行并把 job 直接置 `done`；R3、R6、R7、R8 由 `oauth_revocation` worker 分批（每批 1000 族）执行，完成置 `done, done_at`。每个原因的动作：

| 原因 | consent | refresh_family | access_token | webhook |
|---|---|---|---|---|
| R1 | `revoked_at=now, revoked_by` | (user, client∈miniapp 两环境) 全部 revoked | 同族 + 无族的 user token 全部 revoked | `authorization.revoked{reason:"user_revoked"\|"tenant_revoked"}` |
| R2 | 该用户全部 | 全部 | 全部 + device token | `user.deleted`（删除）/ `authorization.revoked{reason:"user_banned"}` |
| R3 | 不动（恢复后无需重新同意） | 该小程序全部 | 全部（含 client token） | `authorization.revoked{reason:"app_suspended"}`（仅发一次汇总事件，不逐用户） |
| R4 | 不动 | `device_key_id` 全部 | 同族 + 该设备 device token | 逐小程序 `authorization.revoked{reason:"device_revoked"}` |
| R5 | 不动 | (host_app 设备, user) 全部 | 同族 | 同 R4，reason `host_session_revoked` |
| R6 | consent.scopes 去掉该 scope；空则 revoked | 含该 scope 的族 | 含该 scope 的 token | `authorization.revoked{reason:"scope_disabled", scope}` |
| R7 | 不动 | 租户全部 | 租户全部 + device token | 不发（租户级事件由 `mp-saas` 发 `app.listing_changed`） |
| R8 | 不动 | 该宿主全部设备的族 | 同族 + 该宿主全部 device_session、`manifest_token` | 不发（宿主级事件） |

R4 与 R8 同时吊销相关设备的 `mp_dist.manifest_token`（`mp-dist.md` §4.1）。

R2、R4、R5 的调用方在已加锁的租户事务内调用 `RevocationChain::execute_with_effects`。撤销链按原因执行表中的动作，写入统一的完成记录，并返回提交后应删除的凭据摘要。调用方事务失败时，令牌动作和任务记录一起回滚。

R8 任务由 `MP_ROLE=worker` 进程中的 `oauth_revocation` 执行。任务原因是 `host_app_suspended`，范围包含 `host_app_id`。例如，宿主有 2,500 个待处理 refresh 族时，worker 提交三批，分别处理 1,000、1,000、500 个族并吊销关联访问令牌。最后一批还撤销任务创建前的设备会话和清单令牌，并写入完成时间。重启后从尚未撤销的族继续。

R7 由同一 worker 执行。任务原因是 `tenant_suspended`，范围包含 `tenant_id`。租户封禁前的 refresh 族、用户与客户端访问令牌及设备会话会被撤销，清单令牌保留原有到期时间和撤销状态。租户暂停期间，分发面按实时租户状态返回 3301。租户恢复后，仍有效的清单令牌可以继续使用。

R7、R8 从最后一批 PostgreSQL 撤销写入取得受影响的设备会话摘要。事务提交后，worker 删除这些 `mp:dv:{hash}` 键，保留任务创建后的会话及范围外的缓存。R8 同时删除对应的清单缓存。原生设备登出与宿主用户撤销在成功响应前执行同样的精确删键。回滚保留缓存，Redis 超时后设备会话仍以实时数据库确认结果为准。

Worker 在每批刷新族事务提交后删除该批实际撤销的 `mp:at:{hash}` 键。最后一批同时清除补扫影响的访问令牌缓存，包括 R7 撤销的独立用户和客户端令牌。任务之后签发的独立令牌、其他租户和 R8 下其他宿主的令牌缓存继续有效。

设备换钥、原生设备登出与宿主用户撤销从各自事务取得被撤销的访问令牌摘要，在成功响应前删除对应的 `mp:at:{hash}` 键。设备换钥和登出覆盖当前设备的刷新族，宿主用户撤销覆盖当前宿主与目标用户匹配的刷新族。事务回滚保留原缓存。

Redis 缓存后端启用时，`oauth_revocation` 转发已提交的撤销完成通知到本环境的 `mp:revocation`。例如，订阅端收到 `{"job_id":42,"reason":"host_session_revoked"}`，再用任务 ID 回查影响范围。回滚和对完成任务的重复写入均无通知。Redis 抖动时数据库撤销结果保持生效。

用户自助撤销：`open.authorizations.revoke`（用户 token，"我的授权"）与 `tenant.users.authorizations.revoke` → R1。用户删除 `privacy.delete_user` 任务：R2 + 清 PII（schema §14）。

`TerminalUserService::transition` 为已授权调用方提供 R2 状态转换。在同一租户事务内撤销用户凭据及同意记录，清空设备关联并写完成任务。服务在提交后删除受影响的设备会话与访问令牌缓存。返回 `true` 表示发生状态转换，重复设置同一状态返回 `false`。解封后宿主可签发新会话，原有设备会话仍返回 3414。删除状态不可逆。

```rust,ignore
let users = TerminalUserService::new(auth_pool, clock).with_redis(cache_client, metrics);
let changed = users
    .transition(tenant_id, user_id, TerminalUserState::Banned)
    .await?;
```

原生注册与登录在账号绑定和签发新会话的同一事务中取得被撤销的匿名会话摘要。事务提交后，OAuth 使用认证进程的 Redis 命名空间删除对应键，再返回新的绑定会话。事务回滚时保留旧缓存，并保留原账号与设备绑定状态。

## 11. 平台原生账号（`source=native`）

宿主 `user_source=native` 时：
- `oauth.native.register{login_id, login_id_kind, password, otp}`：先 `:otp{login_id, purpose:"register"}` 发码，短信或邮件通过 `mp-notify`。验证码通过后写入 `mp_user(source=native, login_id, password_hash=argon2id)`，唯一索引冲突返回 `UserExists`，随后绑定 `device_key.user_id`。
- `oauth.native.login{login_id, password | otp}` 使用 `sign_in_throttle`，限流主体由租户密钥对规范化登录标识做域分离 HMAC 派生。连续 5 次凭据校验失败后要求 OTP。达到 10 次后锁定 15 分钟。成功或锁期结束后重置。成功绑定设备并返回新的 `device_session`、`user_ref` 和 `expires_in`。
- `oauth.session.logout`：解绑 `device_key.user_id` → R4 的子集（只吊销该设备族，不吊销设备公钥）。

`oauth.session.devices` 使用当前设备会话列出同一原生账号在本宿主绑定的设备。响应包含公开设备引用、当前设备标记、平台、末次登记时间和原样回传的 `revision`，并由 Auth 验证当前绑定。同一台设备返回一项，仍占用账号设备名额的离线设备也可管理。

`oauth.session.devices.logout` 接收 `{device_key_ref, revision}`。请求设备与目标必须属于同一原生账号、租户和宿主，目标不能是当前设备。事务按 ID 锁定两台设备并复核请求凭据和目标版本，通过后沿用单设备登出的解绑及撤销流程。目标超出范围或已经退出时返回 404，设备版本更新时返回 409。浏览器应刷新列表后让用户重新确认。 [合约示例](../../../crates/mp-server/tests/native_login_postgres_contract_test.rs)

邮箱用 `native:otp{login_id,purpose}` 请求验证码，支持 `register` 与 `login`，公开回执为 `{queued:true, expires_in:600}`。真实邮件任务与 `mfa_challenge` 同事务写入。登录目的对未知账号保留相同回执和发码额度。租户内以大小写不敏感的邮箱为单位，注册、登录及不同设备共享每分钟和滚动 24 小时额度。验证码绑定租户、宿主、设备和用途，登录验证码还绑定发码时的账号。

`native:register` 消费有效验证码，创建账号、绑定设备与当前会话并返回 `{user_ref, username}`。`username` 由数据库分配，为同时包含字母和数字的随机 16 位公共用户名。`native:login` 接收密码或邮箱验证码之一，验证码登录保留原生账号锁定和设备额度，成功后清除累计失败次数。短信派发待实现。

```sh
curl --request POST --header "Authorization: Device ${DEVICE_SESSION}" \
  --header 'Content-Type: application/json' \
  --data '{"login_id":"new@example.test","purpose":"register"}' \
  "${AUTH_ORIGIN}/oauth2/native:otp"
```

注册和登录接收宿主设备挑战换取的匿名 `Authorization: Device` 凭据。验证码或口令校验成功后，绑定事务锁定活跃租户、原生宿主、目标用户和设备，复验本次匿名凭据仍有效，并按租户套餐核对用户设备额度。事务写入 `device_key.user_id`、退役同设备的匿名凭据，并沿用原设备会话的宿主密钥环境签发新的 `mpdv_`。其他设备的会话独立保留。设备更换账号需先退出，再重新取得匿名设备会话；两个并发绑定请求只能有一个提交。

注册要求 `login_id_kind` 与规范化标识一致，密码至少八个字符且最多 1,024 字节。注册仅消费当前设备和联系地址的注册验证码。确认该地址已有账号后返回 1201，本次已验证的验证码随即失效。新账号插入、验证码消费、设备绑定和新会话签发在同一事务内完成。后续步骤失败时，新账号与凭据更新一起回滚，验证码可以在有效期内重试。

原生验证码存入带租户 RLS 的 `mp_auth.native_otp_challenge`。Auth 使用已有租户派生密钥分别计算联系地址摘要和验证码摘要。每租户、每规范化联系地址跨设备和用途共享 60 秒一次、滚动 24 小时十次的发码额度。使用同一匿名设备、登录标识及用途下最新签发的验证码，十分钟内允许校验，五次失败后锁定，成功后即消费。发码计数和验证码消费在数据库事务内串行化。注册或登录调用方可在同一外层事务中验证后绑定设备，错误码校验导致的失败计数需要提交。

`POST /oauth2/native:otp` 使用匿名设备授权头，接受 `{"login_id":"member@example.org","purpose":"register"}` 或 `purpose="login"`。按规范化标识选择邮件或短信，验证码和投递任务在同一租户事务提交。返回 `data.expires_in` 表示本次验证码的有效期，队列消费者异步投递。达到发码上限时返回 429 / 1005 和 `Retry-After`。新任务写入失败时，验证码和发码计数一并回滚。

原生账号登录标识接受 ASCII 邮箱和 E.164 手机号。邮箱按 ASCII 小写匹配，手机号保留国际区号。口令与 OTP 选择其一，OTP 为六位数字。口令错误、未知账号和停用账号采用相同的失败响应。要求 OTP 时返回 1104。账号锁定返回 HTTP 429 和 1005，并提供 `Retry-After` 和 `details.retry_after`。未锁定时，距离上次失败满五分钟后重新计数。账号限流在多设备及多 Auth 实例间共享。

```sh
curl --request POST \
  --header "Authorization: Device ${ANONYMOUS_DEVICE_SESSION}" \
  --header 'Content-Type: application/json' \
  --data-binary @native-login.json "${AUTH_ORIGIN}/oauth2/native:login"
```

请求文件示例为 `{"login_id":"member@example.org","otp":"123456"}`。换发成功后，宿主使用响应中的绑定设备会话访问后续 OAuth 接口。

注册使用同样的匿名设备授权头，请求 `POST /oauth2/native:register`。请求体示例为 `{"login_id":"member@example.org","login_id_kind":"email","password":"example-passphrase","otp":"123456"}`。成功响应与登录共享 `device_session`、`user_ref` 和 `expires_in` 字段，并带 `Cache-Control: no-store`。

`native_otp_cleanup` 按到期时间清理已过期满 24 小时的记录，每批最多 1,000 条。发码和校验期间被锁定的行留待后续批次处理。跨租户清理使用 Auth worker 角色，并在同一事务内校验 PostgreSQL 租约。留存期覆盖滚动发码额度所需的记录。

`POST /oauth2/session:logout` 接收已绑定原生用户的设备凭据与空 JSON 对象。Auth 将设备解绑、该设备的 `mpdv_` 及 OAuth 刷新族和所属访问令牌的撤销放在同一租户事务，写入已完成的 `device_logout` 记录。设备公钥和清单令牌保留，可用于后续设备登记或重新登录。映射宿主的设备凭据返回 1103，已经失效的设备凭据返回 3414。

```sh
curl --request POST \
  --header "Authorization: Device ${DEVICE_SESSION}" \
  --header 'Content-Type: application/json' \
  --data '{}' "${AUTH_ORIGIN}/oauth2/session:logout"
```

## 12. 签名密钥轮换

```rust
pub trait KmsSigner: Send + Sync {
    async fn sign_rs256(&self, kms_ref: &str, payload: &[u8]) -> Result<Vec<u8>, KmsError>;
    async fn create_key(&self, purpose: &str) -> Result<(String /*kms_ref*/, Jwk /*public*/), KmsError>;
}
```

- 状态 `next → current → retired`（state-machines §7）。`signing_key_rotation` worker（`MP_ROLE` 含 `auth` 或 `worker`）每日：若无 `next` → 创建（`kid = base32(sha256(public_jwk))[..16]`）；`current.activated_at < now − 90d` 且 `next.created_at < now − 7d`（JWKS 已发布 next 满 7 天，客户端缓存已更新）→ 原子切换：current → retired（`retired_at`），next → current，再创建新 next。`retired` 7 天后从 JWKS 移除。
- 紧急轮换 `admin.signing_keys.rotate{emergency:true}`：需第二审批；立即 next → current，旧 current 直接移除出 JWKS（已签发 id_token 失效，开发者需刷新）。
- 签名在 KMS 内完成（私钥不出 KMS）；本地开发用 `kms=local` 后端（文件中的 RSA 2048 私钥，仅 `RUN_MODE=development`）。JWKS 结果缓存 Redis 60s。

## 13. Scope 目录

`scope_catalog`：种子数据为架构 §V 表 + `consent_required`、`reconfirm_each_time`（phone、email）、`tenant_disableable`、`min_auth_tier`（`phone/email/unionid/offline_access`: standard；其余 basic）。`admin.scopes.*` 修改后 `platform_settings.scope_catalog_revision += 1`，各实例按 revision 刷新本地缓存。`admin.scopes.deprecate` 是唯一的下线方式（不提供删除接口，已签发 consent 引用 scope 名）：置 `scope_catalog.deprecated = true`（不再出现在新授权与同意页，已有 consent 保持）；租户也可用 `disabled_scopes` 禁用。

## 14. userinfo 与开放 API 鉴权

- `GET /oauth2/userinfo` 用签发域名确定租户，仅接受该租户当前有效的用户 Bearer。响应是带 `Cache-Control: no-store` 的 OIDC JSON，`sub` 为当前小程序的 OpenID。有效的 `profile`、`phone`、`email`、`unionid` 分别允许返回 `name, picture, locale`、`phone_number`、`email`、`unionid`。手机号和邮箱披露在同一租户事务内先写入 `pii.reveal`，审计仅记录字段名。过期令牌返回 1101，已撤销或跨签发域令牌返回 3414。
- `/v1/open/*`：`OAuthBearer` 解析 → `OpenContext{tenant_id, client_id, miniapp_id, kind, user_id?, scopes}` 并注入 `TenantContext`；`Scope` 中间件按路由声明的 scope 校验，缺失 → `OAuthInsufficientScope`（3419，403，`WWW-Authenticate: Bearer error="insufficient_scope"`）；3412 只用于 authorize / token 端点。`kind` 不符（如 user 路由用 client token）→ `PermissionDenied`。
- `open.users.me`（user）→ `{openid, unionid?(scope unionid), profile?(scope profile)}`；`open.users.get`（client，`openid`）：openid 必须属本小程序（`openid_mapping`）且该用户 consent 未撤销，否则 `ResourceNotFound`。
- `open.users.phone`（client，`phone`）"二次确认"判定：`phone` 是 `reconfirm_each_time` scope，不进持久 consent；因此要求存在本小程序（任一环境客户端）为该用户签发的、`'phone' = ANY(scopes)`、`created_at > now − 10 分钟` 的 `access_token(kind=user)` 行（即用户 10 分钟内刚确认过）；否则 `OAuthConsentRequired`（3413，`details.scopes=["phone"]`）。每次披露写审计 `pii.reveal`。
- `GET /v1/open/authorizations` 接受当前租户签发、带 `openid` 的 `.sdk` 用户 Bearer。宿主「我的授权」使用默认的 `view=account`，列出该账号在本租户的未撤销授权。小程序调用使用 `view=app`，由令牌锁定当前小程序。响应带 `Cache-Control: no-store`，返回 `data.items`（`id`、`app_id`、`name`、`scopes`、`granted_at`、`last_used_at`）及 `data.next_cursor`。`limit` 为 1–100，默认 20。续页游标绑定租户、账号与视图，跨视图或过期游标返回 1004。开发者 OAuth Bearer 领取资料使用 UserInfo，其访问授权列表返回 1103。
- `DELETE /v1/open/authorizations/{id}` 接受当前签发域签发且含有效 `openid` 的 `.sdk` 用户 Bearer。`id` 是授权列表中的 UUID。省略 `view` 或使用 `view=app` 时，以令牌绑定的租户、账号和应用定位授权。找不到匹配记录时返回 1002。`view=account` 返回 1103，宿主跨应用撤销需要独立的宿主授权依据。响应带 `Cache-Control: no-store`。
- R1 在同一个事务内标记 `revoked_by='user'`，使未兑换的授权码过期，撤销该用户在该应用的 SDK、生产和沙箱 OAuth 刷新族及访问令牌，并写入已完成的撤销任务。已订阅的客户端收到 `authorization.revoked`，内含 `reason=user_revoked` 及已有的应用专属 `openid`（如存在）。入队失败时撤销一并回滚。签发授权码、确认同意、兑换和刷新先取得账号共享锁，再读取当前授权。R1 取得冲突的账号行锁后重新验证 Bearer，再撤销凭据。并发请求只会提交一条撤销记录；使用已撤销的 Bearer 重试返回 3414。

## 14a. 控制台侧接口（本模块属主）

- `dev.oauth_client.get/update`（组织 Admin+，`?env=production|sandbox`）：`redirect_uris` 必须 `https://`（sandbox 允许 `http://localhost`）且精确存储；`allowed_domains.*` 只接受主机名（可含一级通配 `*.example.com`），≤ 50 项；`ip_allowlist` ≤ 20 个 CIDR；`token_endpoint_auth_method=private_key_jwt` 需 `auth_tier=enterprise` 且提供 `jwks`；`webhook_url` 首次设置或变更时生成新 `whsec_` 密钥（明文仅本次响应返回，KMS 加密存 `webhook_secret_enc`）并清零 `webhook_disabled_at`、`webhook_consecutive_failures`（`mp-notify.md` §4）。变更后失效发布快照（清单返回 `scopes` 与 SDK 域名白名单）。
- `dev.oauth_client.secret.rotate`：生成新 `client_secret`（argon2id 存 `secret_hash`），**无宽限期**（schema 只有一个 `secret_hash`），立即删除 Redis 正缓存；审计 SECRET 类。
- `dev.authorizations.stats`：`{authorized_users, by_scope[{scope, users}]}`（`consent` 聚合，Redis 缓存 10 分钟）；`dev.authorizations.list?openid=`：按 openid 精确查，返回 `{openid, scopes, granted_at, last_used_at, revoked_at}`，不返回 PII。
- `tenant.users.list/get/ban/unban`（TenantAdmin）：PII 掩码返回（手机号中间四位、邮箱用户名截断）；`ban` → `mp_user.state=banned` + R2（`user_banned`）；`unban` → `active`，不恢复已吊销 token。
- `GET /api/v1/tenant/users/{usr}/authorizations` 依租户控制台身份和 `tenant.users.authorizations.list` 权限读取该用户的有效授权。`usr` 使用公开 `mp_usr_` 引用。列表支持标准控制台分页，按授权记录创建时间和 ID 稳定排序，返回公开应用 ID、名称、作用域、授权及最近使用时间。
- `DELETE /api/v1/tenant/users/{usr}/authorizations/{id}` 校验 `tenant.users.authorizations.revoke` 权限及所属用户。`id` 取自授权列表，请求体为空。撤销 `revoked_by='tenant'`、作废 OAuth 凭据、记录 R1 完成任务、入队 webhook `reason=tenant_revoked` 和写入带请求 ID 的 ADMIN 审计均在一个事务完成。跨租户或不属于该用户的记录与未知授权均返回 1002。审计失败时整笔操作回滚，成功后重复撤销只返回成功回执。

调用示例使用租户控制台令牌、终端用户公开引用和列表返回的授权 ID。重试同一次撤销时复用该请求的 UUID v7。

```sh
curl -H "Authorization: Bearer ${TENANT_CONSOLE_TOKEN}" \
  "${MP_BASE_URL}/api/v1/tenant/users/${USER_REF}/authorizations?page=1&page_size=20"

curl -X DELETE -H "Authorization: Bearer ${TENANT_CONSOLE_TOKEN}" \
  -H "X-Request-Id: ${REQUEST_ID_V7}" \
  "${MP_BASE_URL}/api/v1/tenant/users/${USER_REF}/authorizations/${CONSENT_ID}"
```

## 15. 威胁与缓解

| 威胁 | 缓解 |
|---|---|
| 授权码重放 / 截获 | 60s、一次性、PKCE S256 必须；重放吊销族 |
| PKCE 降级 | 只接受 S256；缺 challenge 拒绝；verifier 失败即作废 code |
| redirect 篡改 | 精确匹配注册值；SDK 流不使用 redirect |
| refresh token 窃取 | 轮换 + 重用检测整族吊销 + webhook；绑定 device_key 与 client |
| 客户端冒充 | 机密客户端认证；private_key_jwt jti 防重放；IP 白名单 |
| consent 绕过 | `consent_ref` 一次性且绑定设备与用户；`reconfirm` scope 不持久化 |
| 跨租户 token 使用 | token 行带 `tenant_id`，Bearer 中间件以 token 的租户设置 TenantContext；issuer 按 Host 分租户 |
| 时序攻击 | hash 查找 + 常量时间比较 |

## 16. 配置

`OAUTH_SIGNING_KEY_REF`、`PLATFORM_AUTH_BASE_DOMAIN`、`OAUTH_ACCESS_TTL_SECS`（900）、`OAUTH_CLIENT_TOKEN_TTL_SECS`（3600）、`OAUTH_REFRESH_SLIDING_DAYS`（30）、`OAUTH_REFRESH_ABSOLUTE_DAYS`（90）、`OAUTH_CODE_TTL_SECS`（60）、`OAUTH_CONSENT_TTL_SECS`（600）、`SIGNING_KEY_ROTATE_DAYS`（90）、`TRUSTED_PROXIES`、`KMS_BACKEND`（`aws|gcp|vault|local`）。

## 17. 指标

`mp_oauth_authorize_total{result}`、`mp_oauth_tokens_issued_total{grant_type,kind}`、`mp_oauth_token_failures_total{grant_type,error}`（名称以 `ops/observability.md` §3 为准）、`mp_oauth_refresh_reuse_total`、`mp_oauth_pkce_fail_total`、`mp_oauth_revocations_total{cause}`、`mp_oauth_introspect_latency_seconds`、`mp_signing_key_age_days`。

## 18. 测试点

| 层 | 用例 |
|---|---|
| L0 | scope 计算：requested − granted − silent；reconfirm 每次出现；租户禁用 / tier 不足 → 3412 |
| L0 | PKCE 向量（RFC 7636 附录 B）；verifier 字符集与长度；at_hash 计算 |
| L1 | `ck_code_ttl`：插入 61s 过期 code 被拒；code 并发兑换只有一个成功（FOR UPDATE） |
| L2 | 完整授权码流（含 consent 部分同意）；`prompt=none` 需同意时 3413 |
| L2 | code 重放：第二次 3411 且第一次签发的 refresh 失效；PKCE 不符 3411 且 code 作废 |
| L2 | refresh 轮换 3 代后重用第 1 代 → 3415、整族失效、webhook 发出 |
| L2 | 撤销链 R1–R8 各一条：执行后 introspect `active=false`，Redis 缓存未返回旧结果 |
| L2 | private_key_jwt：jti 重放拒绝；aud 不符拒绝；basic 客户端用 post 方式被拒 |
| L2 | 密钥轮换：next 发布 7 天后切换，旧 kid 验签 7 天内仍在 JWKS |


## 设备挑战错误码（ADR-0003）

挑战过期、签名不符、挑战已用，统一返回 3411 `OAuthInvalidGrant`，`details.reason ∈ {challenge_invalid, signature_invalid}`（过期与已用合并为 `challenge_invalid`，不泄露区别）。
