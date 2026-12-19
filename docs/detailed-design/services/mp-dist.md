# mp-dist 分发面：清单、列表、搜索代理、事件、宿主会话、设备

> 权威级别：服务端模块设计（第 4 级）。接口 `api/catalog.md` §6（`/v1/dist`）；表 `db/schema.md` §9（`mp_dist`）、§10（`mp_user`、`device_key`）；约定 `api-conventions.md` §1（中间件链）、§8（dimina 版本过滤）、§9（`no-store`）；错误码 3000–3001、3301–3302、3400–3403、1006。架构 §T（dimina 对接）、§Z；契约修订 R26（清单令牌 `mt=mpmt_…`）、R27（`dist.launch.check` 强制下架）、R28（启动票据 `mplt_`）、R30（Web `webBaseUrl`）。

## 1. 职责

宿主 App 与 dimina 直接调用的全部接口：清单（灰度分桶）、清单令牌、启动检查与启动票据、已上架列表、搜索代理、事件批量上报、宿主会话签发 / 吊销、设备注册、`code2session` 兼容路径。鉴权：清单 GET 用清单令牌（§4.1）；`code2session` 用 AppSecret（§11）；其余全部先过 `HostSignature`（`mp-identity.md` §9）。

## 2. 模块树

```text
mp-dist/src/
  manifest.rs      ManifestService（§4、§5）
  manifest_token.rs ManifestTokenService + ManifestToken 中间件（§4.1）
  launch.rs        LaunchCheckService（§4.2）
  bucketing.rs     bucket()、select_slot()
  cdn.rs           CdnSigner（§6）
  catalog.rs       AppsListService（§7）
  search_proxy.rs  → mp-search::DistSearch
  events.rs        EventIngestService（§8）
  host_session.rs  HostSessionService（§9）
  device.rs        DeviceService（§10）
  code2session.rs  Code2SessionService（§11，委托 mp-auth）
  api/dist.rs
```

## 3. 公共请求上下文

```rust
pub struct HostContext { pub tenant_id: Uuid, pub host_app_id: Uuid, pub host_key_id: Uuid, pub environment: Environment }
pub struct ClientInfo {   // 清单 GET：由清单令牌绑定的 device_key 推出；POST：来自 body/header
    pub device_hash: [u8; 32],      // HMAC-SHA256(tenant_key, device)，服务端计算，原值不落库
    pub sdk: Option<semver::Version>, pub dimina: Option<semver::Version>, pub os: Option<String>, pub lang: Option<String> }
```

- `tenant_key`：每租户 32 字节随机密钥，KMS 信封加密存于 `tenants.tenant_key_enc`（schema §1，永不轮换）。`device_hash` 与 `openid` 派生共用 `tenant_key` 但 HMAC 输入域分离（前缀 `"dev\x00"` / `"oid\x00"`；与 `ids-time-config.md` §1 一致）。
- `sdk < MIN_SDK_VERSION` → `SdkTooOld`（1006）。

## 4. 清单 `GET /v1/dist/apps/{appId}/manifest`

query：`mt`（必填）、`lang`（可选）；`ts`、`sign` 可选，Android / Harmony 宿主可能附带，服务端**不校验**（R26）。dimina 原样 GET 这个 URL（无 header 钩子，iOS / Web 会复用旧 URL）。`sdk`、`dimina` 版本取自清单令牌所绑定设备最近一次上报（`device_key.sdk_version`、`launch.check` 时的 `X-Dimina-Version` 缓存），不依赖 query。算法：

1. 先检查来源 IP 配额。随后用 `ManifestToken`（§4.1）解析 `{tenant_id, host_app_id, device_key_id, device_hash, platform}` 和 `TenantContext`，再检查令牌及宿主配额。
2. `resolve_app(tenant, appId)`（`mp_app_` 或别名）→ 读发布快照（§5）。不存在 → `MiniAppNotFound`（3000）。
3. 状态判定（顺序固定；所有失败一律非 2xx + 信封，dimina 原生端遇非 2xx 保持本地包或中止启动，catalog §6）：
   a. 租户 `suspended` → `MiniAppDelisted`（state-machines §5：避免宿主报错刷屏）。
   b. `miniapp.state = suspended` → `MiniAppSuspended`（3001）；`tombstoned` → `MiniAppNotFound`。
   c. `listing ∈ {delisted, tenant_offline, platform_offline}` → `MiniAppDelisted`（3301）；`unlisted`（未发布）→ `NotInRollout{reason:"not_released"}`。
   d. 宿主绑定：`host_app_id ∉ snapshot.host_ids` → `NotInRollout{reason:"host_not_bound"}`（不泄露其他宿主信息）。
4. 选槽使用 `mp_dist::bucketing`。`bucket` 以 seed 0 对 32 字节设备摘要和 16 字节 UUID 原始字节做 XXH64，再将无符号结果对 100 取余。候选放量比例严格大于桶号时选候选，否则回落 stable。
   ```rust
   use mp_dist::bucketing::{bucket, select_slot};

   let bucket = bucket(&device_hash, snapshot.miniapp_id);
   let release = select_slot(snapshot.stable.as_ref(), snapshot.candidate.as_ref(), bucket);
   ```
   `select_manifest_slot` 在上一步状态与宿主均通过后选择槽位。仅有 candidate 且未命中时，该函数返回 `NotInRollout`（HTTP 404、3302、`reason=not_in_bucket`）。20 组向量的 `device_hash_hex` 解码为 32 字节，`miniapp_id` 解码为 UUID 的标准字节序。 [分桶代码](../../../crates/mp-dist/src/bucketing.rs) [固定向量](../../contracts/fixtures/manifest-bucketing-vectors.json)
5. dimina 版本过滤：所选版本的 `min_dimina`（快照内按 release 记录）存在且 `client.dimina < min_dimina` → 若所选是 candidate 且 stable 满足 → 回落 stable；否则 `NotInRollout{reason:"dimina_too_old", details.min_dimina}`。`dimina` 缺省视为满足（向后兼容，记指标）。
6. 本地化名称：`lang` → 用户偏好不可得 → `Accept-Language` → 租户 `default_locale`；从 `snapshot.i18n_names` 取，缺失回落 `miniapp.name`。
7. 生成 `packageUrl = CdnSigner::sign(storage_key, ttl=600s)`（§6）；设备 `platform = web` 时另生成 `webBaseUrl = CdnSigner::sign_prefix("{storage_key 去掉 .zip}/web/", ttl=24h)`（R30，§6）。
8. 响应（`SuccessResponse` 信封，`Cache-Control: no-store`，`Vary` 不设）：
   ```json
   {"code":0,"message":"成功","data":{"schema_version":1,"appId":"mp_app_…","name":"示例","path":"","versionCode":1042,
    "versionName":"1.3.0","packageUrl":"https://cdn…?exp=…&sig=…","sha256":"…","size":812345,"minDimina":"1.8.0",
    "capabilities":["file","store"],"scopes":["openid","profile"]}}
   ```
   Web 宿主另含 `"webBaseUrl":"https://cdn…/_s/{exp}/{sig}/packages/…/{version_id}/web/"`。设备登记的平台为 iOS 或 Harmony 时，`path` 返回所选版本包的 `app.entryPagePath`，未显式指定时使用该包的首个页面。Dimina v1.8.0 的 iOS 和 Harmony 容器在冷启动下载前要求该字段非空。缺失入口的历史包在这两端返回服务不可用。Android 和 Web 使用空字符串。`capabilities[]` / `scopes[]` = `miniapp.capabilities` 与 `approved_scopes`（catalog §6：SDK 运行期据此对未批准能力返回 `CapabilityNotDeclared` 3004；dimina 忽略未知字段）。`appId` 原样返回请求中使用的标识（别名请求返回别名，避免 dimina 本地目录与请求不一致）。
9. analytics outbox **不**在清单路径写（高 QPS）；改为进程内计数，`UpdateCheck` 由 SDK 事件上报（§8）。

原生宿主可用设备注册或轮换获得的 `MANIFEST_TOKEN` 请求清单。

```sh
curl --get 'https://api.example.test/v1/dist/apps/my_alias/manifest' \
  --data-urlencode "mt=$MANIFEST_TOKEN" --data-urlencode 'lang=zh-CN'
```

运行路径由分发面 catalog 装饰器鉴权，再按已验证的租户解析应用 ID 或当前别名。发布快照按内部应用 UUID 共享，清单回显外部路径标识。当前 API 进程使用 10 秒本地快照缓存。发布写路径接入提交后失效前，共享快照缓存保留在仓储层。启用 Redis 后，清单从同一环境命名空间的 `mp:dimina:{device_key_id}` 读取最近上报版本，写入由启动检查负责。

## 4.1 清单令牌 `mpmt_`（R26）

- 格式：`mpmt_` + base64url(32 字节 CSPRNG)，无填充（只含 `[A-Za-z0-9_-]`，Android 不解码 query 也安全）；库内只存 `sha256`（`mp_dist.manifest_token`，schema §9）。绑定 `host_app_id` + `device_key_id`；允许的 appId 集合 = 该宿主 `miniapp_host_binding.state=approved` 的小程序（不存于令牌，按快照 `host_ids` 判定）。
- `dist.device.register` 返回首个令牌，`dist.manifest_token.rotate` 换新，有效期均取 `MANIFEST_TOKEN_TTL_DAYS`，默认 30 天。宿主和 SDK 将令牌写入 dimina 的 `updateManifestUrl`，例如 `/v1/dist/apps/{appId}/manifest?mt=…&lang=…`。
- `ManifestToken` 按 `sha256(mt)` 读取 Redis 正缓存 `mp:mt:{hash}`。缓存只保存 `{tenant_id, host_app_id, device_key_id, expires_at}`，有效期取 60 秒及令牌剩余时间中的较短值。命中时由 PostgreSQL 使用该摘要与绑定核对实时状态。缓存缺失、异常或与数据库不一致时按摘要完整查询，从而保留 3404 的 `invalid`、`expired`、`revoked`、`device_revoked`、`host_mismatch` 原因及宿主暂停的 3403。清单处理器使用实时租户状态，暂停期间返回 3301。异步更新 `last_used_at`，每令牌每分钟最多一次。
- 轮换 `POST /v1/dist/manifest-token:rotate{device_key_ref}` 需要 Host 头签名和设备签名（头 `X-Device-Ts`、`X-Device-Sign = base64url(Ed25519(device_priv, "mp-mt-rotate\n" ‖ device_key_ref ‖ "\n" ‖ ts))`，`|now − ts| ≤ 300s`）。该设备其余未吊销令牌取原截止时刻和轮换时刻加 `MANIFEST_TOKEN_OVERLAP_DAYS` 中的较早值，默认重叠期为 7 天。同一设备未吊销令牌超过 2 个时吊销最旧的。SDK 在到期前 7 天内调用。
- 设备换钥在设备范围内写入 `revoked_at`。R8 在 worker 完成宿主撤销任务时吊销任务创建时已有的令牌。两个入口在同一事务取得受影响的未过期摘要，提交后等待对应 Redis 键删除，回滚保留已有缓存。R7 租户暂停按实时租户状态拒绝鉴权，恢复后仍在原有效期的清单令牌可继续使用。
- 租户封禁的 R7 保留清单令牌。清单在加载发布快照前检查实时租户状态，暂停时返回 3301。恢复后，仍有效的令牌按原到期时间使用。
- 限流（`DistRateLimit`）：每令牌 60 rpm、每来源 IP 1200 rpm（容纳 NAT）、每宿主 App 清单总量 `DIST_MANIFEST_RPM_PER_HOST`（默认 20000，容量模型头部宿主约 18.7k rpm）；搜索每宿主 3000 rpm，`launch.check` 每设备 30 rpm；超限 `RateLimited`（1005）。路由在认证后选择对应凭据限流策略，见 `mp-server.md` §5。

清单的来源配额在令牌校验前执行，用专用配额接管根级 IP 检查。令牌与宿主配额在认证后、发布快照查询前执行。宿主窗口合并同一宿主的多个令牌和来源。超限响应使用触发限制的窗口和 `Retry-After`。允许响应的限流头报告剩余请求数最少的窗口。 [部署配置](../ops/deployment.md#9-入口waftls租户自定义域名)
- 清理：`ttl_cleaner` 删除 `expires_at < now − 1d` 的行。

首签由 `ManifestTokenRepository::issue` 执行。调用方传入已验证的宿主、设备和签发时间。仓储再次校验租户及活动绑定，在当前事务写入摘要。宿主和设备的共享行锁持续到最外层事务结束。设备注册在提交后向调用方交付令牌。 [仓储代码](../../../crates/mp-server/src/repository/diesel_impl/manifest_token.rs)

```rust
let issued = ManifestTokenRepository::issue(conn, tenant_id, host_app_id, device_key_id, now)?;
```

`rotate` 保留新令牌和上一枚最新令牌。上一枚令牌的截止时间取原截止时间与轮换时刻加重叠期中的较早值，默认重叠期为 168 小时。HTTP 轮换事务提交后，按摘要删除被轮换设备的旧缓存键。`lookup` 按摘要点查，先判定已撤销和已过期，再校验设备和宿主。令牌在到期时刻失效。宿主暂停使有效令牌立即被拒绝，撤销链在数据库中记录持久撤销时间。设备状态或公钥更新触发的撤销限定在该设备范围内。

正式轮换路由先校验 Host 签名，再解析唯一的设备时间戳和签名。迁移 0054 提供分发角色的租户内公钥锁，按租户、宿主、设备次序锁定当前有效的绑定。同事务验证 Ed25519 证明并签发新令牌。旧设备公钥在换钥后无法轮换。成功与业务错误响应使用 `Cache-Control: no-store`。 [轮换路由](../../../crates/mp-server/src/surfaces/manifest_rotation.rs)

`ManifestTokenVerifier` 通过已有 `WithCredential` 装饰器为生成的清单方法鉴权。它验证唯一且格式规范的 `mt`，在 PG 点查后注入 `TenantContext`、宿主与设备属性和按令牌划分的限流标识。`last_used_at` 由后台任务尽力更新，数据库条件在多个服务实例之间限制频率。Redis 删除超时或并发写入旧绑定时，数据库仍验证清单令牌与当前状态。 [清单令牌验证器](../../../crates/mp-server/src/surfaces/manifest_token.rs)

```rust
let verifier = Arc::new(ManifestTokenVerifier::new(pool, Arc::new(SystemClock)));
let manifest = WithCredential::new(handler, verifier);
```

## 4.2 启动检查 `POST /v1/dist/launch:check`（R27、R28）

宿主**每次启动小程序前必调**（Host 头签名）。body `{app_id, device_key_ref, installed_version_code?}`，头 `X-Dimina-Version`、`X-SDK-Version`。

1. `device_key` 必须属本宿主且 `active`，否则 `HostKeyInvalid`（3400，`reason=device_unknown`）；记录 `X-Dimina-Version` 到 Redis `mp:dimina:{device_key_id}`（30 天，供清单 §4 第 5 步使用）。
2. 读发布快照（§5），按下表决定（HTTP 均为 200，业务结果在 `data`）：

| 条件（按序） | `allowed` | `reason` | `action` |
|---|---|---|---|
| 租户 `suspended` 或小程序 `suspended` | false | `suspended` | `keep` |
| 租户 `suspended`（ADR-0003） | false | `suspended` | `keep` |
| 小程序不存在 / `tombstoned` | false | `delisted` | `uninstall` |
| `listing ∈ {tenant_offline, platform_offline}` | false | `delisted` | `uninstall` |
| `listing ∈ {delisted, unlisted}` | false | `delisted` | `keep` |
| 本宿主未绑定 | false | `host_not_bound` | `keep` |
| 本设备将命中的版本（§4 分桶）`min_dimina` 高于上报版本，且无可回落 stable | false | `dimina_too_old` | `keep` |
| 其他 | true | — | — |

判定函数 `mp_miniapp::distribution::decide_launch` 接收实时鉴权得到的租户状态及租户范围内的发布快照。暂停租户先判定。启动检查与清单服务共用同一套选槽和稳定版回落规则。`mp-server` 的原有服务入口调用该库，并负责 HTTP 错误映射和票据签发。

分发角色用当前租户事务、认证宿主和设备引用读取该设备的分桶摘要。读取只接受活跃设备和活跃宿主。租户暂停的业务判定继续使用认证上下文。

Dimina 版本缓存以设备 UUID 写入逻辑键 `mp:dimina:{device_key_id}`，并通过部署 Redis 前缀映射。有效版本保留 30 天。清单读取同一逻辑键用于选槽和稳定版回落。

启动运行配置读取规范 app ID、授权环境下的域名白名单与指定版本的包入口。已校验的包优先使用 `app.entryPagePath`，缺省时取页面列表首项。版本和包关联同时核对租户及小程序。

3. `allowed=true` 时调用 `mp-miniapp` 签发启动票据 `launch_ticket = "mplt_" + base64url(32B)`。宿主把 `ticket_hash, tenant_id, miniapp_id, device_key_id, expires_at = now + 24h` 写入 `mp_dist.launch_ticket`，返回 `{allowed:true, launch_ticket, ticket_expires_at, app_id, path, capabilities[], scopes[], allowed_domains{request[],upload[],download[],socket[]}}`。这是 SDK 运行期能力集和域名白名单的来源（catalog §6、R43）。`allowed=false` 时 `launch_ticket = null`。 [启动票据接入](mp-miniapp.md#21-分发规则的独立接入)
4. 票据用途（R28）：宿主把票据放进启动 query `__mpt`，JS 壳在每次桥调用 `data` 中带上，SDK 原生端用本地票据表反查 appId（`sdk/ext-bridge-protocol.md`）；服务端行用于审计与多进程宿主的反查校验，`ttl_cleaner` 在过期后 1 天删除。
5. 离线：SDK 缓存最近一次结果 24h；`allowed=false` 的结果不过期（catalog §6）。
6. 启动检查按 `DIST_LAUNCH_CHECK_RPM_PER_DEVICE` 限流，默认每设备 30 rpm（`api-conventions.md` §5）。结果只计入 `mp_launch_check_total{allowed,reason}`。

启动票据仓储复用 `OpaqueToken` 生成 `mplt_` 凭据，只保存 SHA-256 摘要、租户、小程序、设备与有效期。仓储按服务端认证的租户和设备查找，以已保存的截止时刻决定是否到期。启动检查服务确认允许启动后调用签发，签发有效期取 `LAUNCH_TICKET_TTL_HOURS`，默认 24 小时。

正式 HTTP 入口使用 Host Key 验签、当前设备归属、共享发布快照、所选版本的包入口及签名环境的白名单完成启动检查。版本未命中发布槽位时返回 3302，所选包缺少有效入口时返回 1003，两个错误都在票据签发前返回。响应携带 `Cache-Control: no-store`。 [启动检查路由](../../../crates/mp-server/src/surfaces/launch.rs)

设备归属校验通过后按设备 UUID 消耗每分钟 30 次的分发额度。第 31 次返回 429、1005 和 `Retry-After`。启动判定指标使用固定的 `allowed`、`suspended`、`delisted`、`host_not_bound` 和 `dimina_too_old` 原因标签。

签发入口 `issue_for_device` 在租户事务中使用一条 SQL 完成授权锁定和票据插入。语句先依次锁定租户、宿主和设备，再从通过校验的授权行插入摘要，并以数据库返回的到期时间完成响应。租户暂停时返回暂停判定，宿主或设备失效时返回设备不可用，两种情况均没有本次票据。 [仓储回归](../../../crates/mp-server/tests/launch_check_device_postgres_contract_test.rs)

`dist_credential_cleanup` 按 `expires_at` 较早者优先清理清单令牌和启动票据。两个表共用 1,000 条批次限额，满批后继续下一批，空闲间隔一小时。清理只处理已经过期满 24 小时的记录，写事务使用分发领域 worker 权限与 PostgreSQL 租约。

## 5. 发布快照缓存

```rust
pub struct Snapshot { pub miniapp_id: Uuid, pub state: MiniAppState, pub listing: Listing, pub tenant_state: TenantState,
    pub stable: Option<SlotRef>, pub candidate: Option<SlotRef>, pub host_ids: HashSet<Uuid>,
    pub i18n_names: HashMap<String, String>, pub default_name: String,
    pub capabilities: Vec<String>, pub approved_scopes: Vec<String> }
pub struct SlotRef { pub version_code: i64, pub version_name: String, pub entry_path: String, pub storage_key: String, pub sha256: String,
    pub size: i64, pub ratio: i32, pub min_dimina: Option<semver::Version> }
```

读取：moka（10s，容量 100k）→ Redis `mp:{tenant}:manifest:{miniapp_id}`（300s）→ PG（`TenantTx::run`，一次 JOIN 查询 miniapp + active releases + versions + package_artifact + approved bindings + i18n）。moka 的同键计算协调冷读和本进程失效。查无记录只在进程内保留 10 秒，数据库错误可由后续请求重试。失效见 `mp-release.md` §11。

PG 入口 `load_release_snapshot(&mut conn, tenant_id, miniapp_id)?` 使用分发角色执行，返回 `Option<ReleaseSnapshot>`。快照含租户默认语言和两个活动槽位。槽位的 `min_dimina` 和 `entry_path` 来自各自的包配置，缺少版本要求时为空。旧缓存缺少入口字段时会从数据库重读快照。读取不存在或属于其他租户的小程序时返回 `None`。

`SnapshotReader::new(pool)` 接收分发角色的 PostgreSQL 连接池。启用 Redis 时用 `with_redis(cache_client, metrics)` 绑定部署缓存和进程指标注册表。调用 `reader.read(&context, miniapp_id).await?` 从请求租户读取发布快照。Redis 读失败时读取 PostgreSQL，写失败时继续返回已读到的快照。`mp_cache_errors_total{op}` 在服务指标端点暴露计数。

事务提交后调用 `reader.invalidate(&context, miniapp_id).await` 清除当前进程缓存，并删除共享键和发布通知。其他实例在 `subscribe_invalidations().await?` 完成订阅后，通过 `apply_next().await?` 处理通知和清除对应的本地条目。

## 6. CDN 签名 URL

`storage::CdnSigner::sign` 异步接收 `ObjectKey` 和整秒 `Duration`，返回 GET URL 和过期时间。CDN 路径用 `CdnSigner::from_kms(cdn_base, kms, key_ref, envelope).await` 创建，存储回落用 `CdnSigner::from_storage(backend, bucket)` 创建。

- `MANIFEST_CDN_BASE` 配置时：`url = {base}/{storage_key}?exp={unix}&sig={base64url(HMAC-SHA256(cdn_key, "/"+storage_key+"\n"+exp))}`（CDN 边缘函数按同算法校验；`CDN_SIGN_KEY_REF` 由 KMS 解出）。
- 未配置 CDN 时将原始有效期传给 `StorageBackend::generate_presigned_download_url`。清单回落链接精确使用 600 秒，由实际存储入口判定过期。
- `exp` 取签发所在 UTC 分钟的最后一秒，加上请求有效期，再向上取整到 60 秒边界。同一对象、同一有效期在同一分钟得到相同链接。例如 Unix 1000 秒签发 600 秒链接，`exp=1620`。
- 前缀签名（Web `webBaseUrl`，R30）：`sign_prefix(prefix, ttl) = {base}/_s/{exp}/{sig}/{prefix}`，`sig = base64url(HMAC-SHA256(cdn_key, "/" + prefix + "\n" + exp))`；dimina Web 在其后拼接文件相对路径，CDN 边缘函数剥离 `/_s/{exp}/{sig}` 段后校验请求路径以 `prefix` 开头。Web 静态文件由 `package_validator` 在校验通过时把包解压到 `{storage_key 去掉 .zip}/web/`（`mp-miniapp.md` §7 第 10 步）。未配置 CDN 时 Web 宿主不支持（`webBaseUrl` 需要前缀签名，对象存储预签名只能签单对象）。

`CdnSigner::verify_prefix` 使用对象路径的目录边界核对授权，边界包含末尾的 `/`。静态资源查询参数独立于路径签名。浏览器编码的资源名逐段解码一次，校验 UTF-8、段边界和对象键长度。源站模式调用 `sign_prefix` 返回 `PrefixUnsupported`。

`rotate_key(kms, key_ref, envelope, rotated_at)` 在解封成功后用新密钥签发链接，并在 `rotated_at + 600` 前保留上一把验签密钥。单对象和 Web 前缀都要同时满足链接的 `exp` 和验签密钥的期限。同一密钥重复安装时保留原截止时间。若已有上一把仍处于宽限期，新一轮轮换返回 `RotationInProgress`。

## 7. 已上架列表 `GET /v1/dist/apps`

`host, category?, featured?, cursor, limit(1–100,20)`（`featured=slot` 时按 `mp_saas.featured_slot.items[].order` 返回该推荐位中仍满足下列条件的小程序，`mp-saas.md` §8a）：SQL（或快照不适用，直接 PG）：`miniapp JOIN miniapp_host_binding(approved, host_app_id) WHERE listing='listed' AND state='active' AND EXISTS active stable release`，排序 `(updated_at DESC, id DESC)`，游标编码 `(updated_at, id)` base64url，24h 过期 → `CursorExpired`。返回 `items[{appId, name(按语言), icon_url(签名 1h), category, versionCode(stable)}]`。Redis 缓存整页 60s（键含 host/category/cursor/lang）。

搜索 `GET /v1/dist/search`：委托 `mp-search::DistSearch::search(host_ctx, q, lang, cursor, limit)`（`mp-search.md` §7），套餐 `search_tier=none` 或引擎关闭 → `SearchDisabled`（3500）。

## 8. 事件批量 `POST /v1/dist/events`

body：`{device, sdk, dimina, os, events[{type, app_id, version_code, scene, ts, locale, reason?, event_id?}]}`，≤ 500 条、≤ 1 MiB。

1. 签名（header 方式）；每 Host Key 限流 120 rpm。
2. 接受 `launch`、`update_check`、`update_downloaded`、`update_applied` 和 `update_failed`。其他类型与超出 `[now−7d, now+5min]` 的事件计入 `dropped`。规范 `mp_app_…` 必须属于签名宿主所在租户。宿主预置的小程序可以上报。只有 `update_failed` 写入分析原因，未知值映射为 `other`。
3. 在同一租户事务中写入 `sdk_event_inbox` 和 `mp_analytics.analytics_outbox`。inbox 保留接收的事件字段和批次元数据，其中 `device` 存储租户 HMAC 的十六进制摘要。outbox 的事件名为 `MiniAppLaunch|UpdateCheck|UpdateDownloaded|UpdateApplied|UpdateFailed`，归一化内部应用 UUID、版本、场景、语言和运行环境。SDK 事件省略未测量的下载耗时。
4. 去重键为 `hex(sha256(host_app_id ‖ device_hash ‖ event_id))`。缺少 `event_id` 时使用 `type ‖ app_id ‖ ts` 作为末段，时间用毫秒。客户端重传仍计入 `accepted`，由 PostgreSQL 去重触发器确保只有一条分析记录。成功应答为 `{"accepted": 1, "dropped": 0}`，同批收件与处理时间一致。
5. 分析后端 `none` 时仍写 outbox（`mp-analytics` worker 丢弃并标 flushed），保证切换后端前数据可回填 7 天。

原生接入通过 `sdk.event_queue(app_id)` 入队，再由 `sdk.flush_events(app_id, dimina_version, os)` 或前台事件调度提交。SDK 会按回执确认事件并持久化 429 的恢复时间。 [Rust 调用示例](../sdk/mp-sdk-core.md#rust-宿主事件入队)

## 9. 宿主会话

`POST /v1/dist/host-sessions:issue`（服务端到服务端，header 签名 + 宿主 `user_source=host`）：`{host_user_id, profile?{nickname, avatar_url, phone?}, ttl?}`

1. `host_app.user_source = host`，否则 `PermissionDenied{reason:"user_source_native"}`（D12：同一宿主不混用）。
2. `host_user_id` 1–128 字符。upsert `mp_user(tenant_id, source='host', host_app_id, host_user_id)`（`ON CONFLICT (tenant_id, host_app_id, host_user_id) DO UPDATE SET nickname=…, …`）；`state=banned|deleted` → `UserDisabled`（1200）。`phone` 仅在租户 `auth_tier ≥ standard` 时存（E.164 校验）。`avatar_url` 只存 URL，不代抓取。
3. `token = "mphu_" + base64url(32B)`；`host_session(token_hash=sha256, expires_at=now+min(ttl, 30d) 默认 7d, user_id)`。
4. profile 变化 → webhook `user.profile.updated`（对已授权 `profile` scope 的小程序）。
5. 返回 `{host_user_token, expires_at}`；宿主把 token 交给 SDK，SDK 在 `/oauth2/authorize` 前通过设备会话绑定（`mp-auth.md` §4）。

请求的 `ttl` 单位为秒。省略时按 604800 秒签发，超过 2592000 秒则按上限签发。原生账号宿主返回 1103 `user_source_native`，封禁或删除的映射用户返回 1200。签发响应的 `Cache-Control` 为 `no-store`。

`HostSessionRepository::issue` 将用户、令牌摘要和资料通知放在同一个租户事务中。会话签发和撤销复用宿主验签的时钟，在获得数据库连接后读取时间。资料通知只向订阅事件且持有未撤销 `profile` 同意的客户端排队，载荷包含该应用的 OpenID 和变更字段名。

`POST /v1/dist/host-sessions:revoke{host_user_id}`：删除该用户在本宿主的全部 `host_session`；对 `device_key.user_id = 该用户 AND host_app_id` 的设备：`user_id = NULL`，并执行撤销链 R5（设备上全部 refresh family 吊销，`mp-auth.md` §10）；不撤销 consent（用户再次登录无需重新同意）。

撤销、绑定与签发按同一用户行串行。撤销请求在处理完成后返回成功，重复请求保持幂等。设备会话查询读取数据库当前状态，已撤销的旧会话立即返回 3414，用户重新签发后继续使用同一公开用户引用。

`ttl_cleaner`：`host_session.expires_at < now − 1d` 批删。

## 10. 设备注册 `POST /v1/dist/device:register`

`{device, public_key(Ed25519 32B base64url), platform, sdk}`：`device_hash` 计算；按 `(host_app_id, device_hash)` 查 `device_key`：
- 不存在 → 插入（`state=active`）。
- 存在且 `public_key` 相同 → 只更新 `platform`、`sdk_version`、`last_seen_at`（幂等重注册）。
- 存在且 `public_key` 不同（重装 / 换机迁移）→ 同一行原地 `UPDATE public_key, state='active', user_id=NULL`，并对该 `device_key_id` 执行撤销链 R4 的令牌动作（refresh family、access token、device_session、manifest_token 全部吊销；行本身不置 `revoked`，因为唯一约束 `(host_app_id, device_hash)` 不允许新建第二行）。

同事务签发清单令牌（§4.1）；返回 `{device_key_ref, manifest_token, manifest_token_expires_at}`。绑定用户时（`device:session` 带宿主 token 或原生登录成功）：统计该用户其他 `active` 且 `user_id = 该用户` 的设备数（不含本设备），≥ `tenant_plan.max_devices_per_user` → `DeviceLimitExceeded`（1206），用户需在"我的授权 / 设备"中移除旧设备。设备会话 token 由 `mp-auth` 签发（设备用私钥签 challenge，`mp-auth.md` §4）。

`DeviceKeyRepository::register_and_issue` 使用当前租户和宿主的有效状态锁。设备写入、换公钥时的撤销和清单签发随事务一起提交。认证域可以调用清单签发函数，清单表由分发域管理。

正式路由在解析 JSON 前按原始字节验签。公钥用无填充 base64url 编码，校验长度及 Ed25519 公钥可用性。响应设置 `Cache-Control: no-store`。SDK 可将第一次注册返回的 `mp_dk_` 引用保存到本地，后续同公钥重注册及换公钥返回相同引用。

## 11. `code2session` 兼容路径

`POST /v1/dist/auth/code2session{app_id, app_secret, code}`：注意此接口由**开发者服务器**调用而非宿主，因此不走 HostSignature，改为 AppSecret 认证 + `oauth_client.ip_allowlist`（非空时校验来源 IP）。

1. AppSecret 校验（`mp-miniapp.md` §4）；失败 → `OAuthInvalidClient`（3410）。
2. 委托 `mp-auth::TokenService::exchange_code_compat(client_id=app_id, code)`：code 必须属于 `client_id = app_id`（production 机密客户端）且 `scopes ⊇ {openid}`，**跳过 PKCE 校验**（兼容微信语义：开发者服务器拿不到 verifier）。安全依据：调用方必须持 AppSecret，code 60s 一次性；`authorization_code` 无 `compat` 列，不区分 code 来源。过期 / 已用 → `CodeExpired`（3402），已用 code 的重放同样吊销其产生的 token 族（state-machines §7）。
3. 返回 `{openid, unionid?(需 unionid scope), session_key}`；`session_key = base64(16 随机字节)`，存 Redis `mp:sk:{openid}` 3 天，用于兼容 `wx.getUserInfo` 加密数据解密（v1 不实现加密数据，仅返回值占位并在文档标注）。

## 12. 指标

`mp_manifest_requests_total{outcome=stable|candidate|not_in_rollout|delisted|suspended|token_invalid}`、`mp_manifest_duration_seconds{cache}`（名称以 `ops/observability.md` §3 为准）、`mp_manifest_cache_hit_total{tier}`、`mp_launch_check_total{allowed,reason}`、`mp_manifest_token_rotations_total`、`mp_dist_events_total{type,result}`、`mp_host_sessions_issued_total`、`mp_dimina_version_missing_total`。

## 13. 配置

`MIN_SDK_VERSION`、`MANIFEST_TOKEN_TTL_DAYS`（30）、`MANIFEST_TOKEN_OVERLAP_DAYS`（7）、`DIST_MANIFEST_RPM_PER_TOKEN`（60）、`DIST_MANIFEST_RPM_PER_IP`（1200）、`DIST_MANIFEST_RPM_PER_HOST`（20000）、`DIST_LAUNCH_CHECK_RPM_PER_DEVICE`（30）、`LAUNCH_TICKET_TTL_HOURS`（24）、`WEB_BASE_URL_TTL_HOURS`（24）、`MANIFEST_CDN_BASE`、`CDN_SIGN_KEY_REF`、`MANIFEST_URL_TTL_SECS`（600）、`DIST_EVENTS_MAX`（500）、`HOST_SESSION_DEFAULT_TTL_DAYS`（7）、`HOST_SESSION_MAX_TTL_DAYS`（30）、`DIST_LIST_CACHE_SECS`（60）。

## 14. 测试点

| 层 | 用例 |
|---|---|
| L0 | `bucket` 固定向量；10 万设备分布均匀（每桶 1% ± 0.1%）；ratio 单调增加时命中集单调 |
| L0 | `select_slot`：仅 stable、仅 candidate 命中 / 未命中、两者都有；dimina 过低回落 stable / 返回 `dimina_too_old` |
| L0 | CDN 签名向量；exp 取整 |
| L1 | 快照 JOIN 查询在 RLS 下只返回本租户；未绑定宿主 `host_not_bound` |
| L2 | 清单全路径：无 `mt` / 伪造 / 过期 / 已吊销 → 3404 非 2xx；附带错误 `ts&sign` 不影响；租户封禁返回 3301；小程序挂起 3001；所有失败非 2xx 且带信封；`Cache-Control: no-store` 头；Web 设备返回 `webBaseUrl` |
| L2 | 清单令牌：轮换后新旧并存 7 天、第三个令牌使最旧失效；设备重注册换公钥后旧令牌 3404 |
| L2 | `launch.check`：表中每一行一条用例；`allowed=true` 返回 `mplt_` 且 24h 过期；平台强制下架返回 `action=uninstall` |
| L2 | 事件：501 条拒绝（`InvalidParams`）；重复 event_id 只入 outbox 一次；未知 type 计入 dropped |
| L2 | host session：native 宿主调用被拒；revoke 后该设备 refresh token 刷新返回 `OAuthTokenRevoked` |
| L3 | 宿主 demo App 用真实 dimina 拉取清单并安装（fixture 固定 `RemoteUpdateManager` 解析） |
