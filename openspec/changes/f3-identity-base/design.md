# Design

## Context

动机见 `proposal.md`。本 change 在 f2 已复制进仓库的 `mp-server`（原 `crates/backend`）之上实现身份底层件与分发访问控制，约束如下：

- 权威契约：`docs/detailed-design/` 中 `api/catalog.md` §2、§6、§7，`db/schema.md` §1、§4、§9、§10、§11，`db/state-machines.md` §6–§7，`_conventions/{api-conventions,error-codes,ids-time-config}.md`，`security/authn-authz.md`；模块设计 `services/mp-identity.md`、`mp-auth.md` §4、§9、§10，`mp-dist.md` §3–§5、§9、§10；时序 `sequences/core-flows.md` SEQ-05、SEQ-09、SEQ-11。
- 表结构由 f2 的全量 DDL（0000–0014）建好，本 change 不新增表与列，只写仓储、服务、中间件与 handler。
- 参考实现（只读）：`agent-code-platform/crates/backend/src/services/{auth,user,tenant,menu,casbin,casbin_adapter}.rs`、`middleware/{auth,tenant,casbin}.rs`、`casbin/model.conf`、`crates/platform/hostim-conformance/src/signature.rs`（`sign`/`verify`/`constant_time_eq`）。
- 规则：handler 只经 `TenantTx::run`；所有仓储测试含 RLS 失败关闭用例（`testing/strategy.md` §3 共有用例）；Redis 自 F 起必选，但运行期不可用时按 `nfr/slo-capacity-limits.md` §5 降级。
- 下游：f5 用设备会话、`mp_user`、设备证书接 IM / P2P；f6 SDK 用设备注册、挑战、清单令牌轮换与启动检查；f7 宿主 demo 用种子数据与 `launch.check`；f8 控制台用三面登录、菜单与按钮码。

## Goals / Non-Goals

**Goals:**

- 三面登录、刷新、会话上限、TOTP 登记 / 校验与按钮码在 G3 前可供 f8 联调。
- 分发面 HMAC 签名中间件与清单令牌中间件成为 `/v1/dist` 与 `/oauth2/device:*` 的唯一鉴权入口。
- 设备 → 设备会话 → `mp_user` 的身份链一次做成最终形态，f5 不再自建账号。
- 撤销链 R2、R4、R5、R7、R8 的令牌动作可执行（R1、R3、R6 依赖 consent / 小程序挂起，属 MVP3 / MVP1）。
- `dist.manifest.get`、`dist.manifest_token.rotate`、`dist.launch.check` 读路径完整可用，配合种子工具支撑 F 退出标准第 6 条。

**Non-Goals:**

- `tenant.host_apps.*`、`admin.host_apps.*` 等控制台 HTTP 接口与其 MFA step-up（MVP1）；F 内 Host App 与 Host Key 只通过 `HostAppService` 与种子工具创建。
- MFA step-up（`mp:stepup:{sid}`）与第二审批：F 只交付登录路径的 MFA 与 enroll / verify / disable。
- `auth.register`、`auth.verify_email`、`auth.password.reset` 的邮件发送（依赖 mp-notify，MVP2）；F 只交付接口骨架所需的口令修改与禁用联动。
- 撤销链 webhook 发送（`authorization.revoked` 等，MVP3），F 只写 `revocation_job` 并执行令牌动作。
- `dist.apps.list`、`dist.search`、`dist.events.batch`、`code2session`（MVP1 / MVP2），发布写入流程（MVP1）。

## Decisions

### D-1 控制台 refresh 改为不透明 `mpcr_`，access 仍为 JWT

控制台 refresh 使用 `mpcr_` 加 32 字节随机数的 base64url 编码，数据库保存 SHA-256。已有 `public.auth_refresh_sessions` 的约束绑定 IM 应用、设备与协议会话。控制台在 `mp_identity.console_session` 持久化稳定的 `sid`，在 `mp_identity.console_refresh_token` 保存当前和已消费摘要。轮换锁定会话，捕获已消费摘要的重用，并在独立请求可见的事务中提交整会话吊销。access token 仍使用 JWT，通过 `sid` 校验会话。Redis `revoked:sid` 缓存计划保留 60 秒。

### D-2 Audience 从路径前缀推导，三密钥分离

`Audience::from_path_prefix` 在 Auth 中间件内决定校验密钥，token 的 `aud` 与期望不符一律 1102。备选"单密钥 + aud 声明"在密钥泄露时三面同时失守，放弃。

### D-3 Casbin 域迁移为一次性数据迁移 `0001b_casbin_domain_uuid`

`resolve_casbin_domain`（`middleware/casbin.rs:63`）改为直接返回 `tenant_id.to_string()`；旧行由迁移按 `tenants.domain → tenants.id` 改写；存在无法匹配的域值时迁移整体失败并列出这些行（不静默丢弃、不新建备份表），由运维修正后重跑。策略基线由 `docs/product/permissions.json` 生成（f1 生成器产物），`init_default_policies` 在新租户创建时写入。备选"运行期兼容两种域值"会让 Casbin matcher 带歧义，放弃。

核心迁移目录使用顺序号 `0080`，并保留 `0001b_casbin_domain_uuid` 作为设计名称。旧策略和显示名称使用各自的域字段。PostgreSQL 运行期按 UUID 解析和写入域，平台策略使用 `*`。升级和反向迁移在应用切换窗口内执行。 [升级步骤](../../../docs/detailed-design/ops/deployment.md#casbin-域切换核心迁移-0080)

### D-4 签名中间件：先查元数据缓存，再解密 `sign_key`

`mp:hostkey:{host_key}` 只缓存 `key_id/tenant_id/host_app_id/state/environment`（60s），`sign_key` 由 `sign_key_enc` 经 KMS 解密后只放进程内 moka 缓存（5 分钟，按 `key_id`）。吊销 / 轮换同步删 Redis 键并广播 `mp:hostkey:evict` 让各实例清进程内缓存。重放缓存 Redis 不可用时放行并计数（可用性优先，时间窗仍限重放范围）。规范串与常量时间比较搬自 `hostim-conformance/src/signature.rs`，只改规范串格式。

共享元数据与本地材料同时命中时，复用分发角色的点查函数，由 PostgreSQL 确认身份字段和当前有效期，省去返回 KMS 信封。Redis 失效通知用于回收缓存，数据库负责判定吊销与到期。缓存不可用、元数据不匹配或进程材料缺失时，读取完整签名记录。PostgreSQL 无法确认当前状态时返回 1003。

### D-5 租户挂起时 `launch.check` 不在中间件拦截

`services/mp-identity.md` §9 第 2 步让签名中间件在租户 suspended 时拒绝，但 catalog §6 与 SEQ-11 要求 `launch.check` 返回 200 `allowed=false, reason=suspended`。实现为：中间件把租户状态写入 `HostContext` 而不拒绝，由路由属性 `tenant_suspended_policy ∈ {Reject1301, PassThrough}` 决定；`launch.check` 标为 `PassThrough`，清单路径不经签名中间件（走令牌中间件并在服务内返回 3301）。

验签成功后把 PostgreSQL 已确认的宿主、密钥环境和租户状态附到请求上。拒绝挂起租户为默认策略，启动检查资源显式配置透传。使用时间异步写入，经数据库条件更新保证跨实例 60 秒内同一密钥只写一次。

### D-6 设备挑战与签名失败的错误码

`mp-auth.md` §4 未指定挑战过期 / 重用 / 签名不符的错误码。选 `OAuthInvalidGrant`（3411）并以 `details.reason ∈ {challenge_invalid, signature_invalid}` 区分：端点位于 `/oauth2`，3411 已映射 OAuth `invalid_grant`，不新增错误码（错误码词典冻结）。设备不存在用 3400 `device_unknown`，与 `launch.check` 一致；宿主令牌无效用 3414。

### D-7 设备证书：无状态签名证书 + 按当前状态在线校验

DD 只给出约束（`security/threat-model.md` TP-1：授权中心签发、可吊销、同租户同宿主、租户可禁 `p2p`），没有表、没有 catalog 方法。为不改动冻结的 schema 与 262 个方法 ID：

- 证书为 CBOR 编码结构 + Ed25519 签名（字段见 spec），签名密钥经新配置 `DEVICE_CERT_SIGNING_KEY_REF`（KMS，`kms=local` 仅 development）引用，`kid = base32(sha256(public_key))[..16]`。
- 不建吊销表：`DeviceCertificateService::status(cert)` 按 `device_key_id` 实时检查 `device_key.state`、公钥哈希是否等于证书公钥、`device_key.user_id` 是否等于证书用户、`mp_user.state`、`host_app.state`、`tenants.state`（PG 只读副本 + 5s 进程缓存），任一变化即 `revoked`，满足 5 秒时限。
- 签发入口不新增 HTTP 方法：f3 交付 `DeviceCertificateService::issue/verify/status` 与验证公钥集合，f5 在 `oauth.im.credentials` 响应与 P2P 信令中携带证书并调用 `status`。

备选 A"新增 `mp_auth.device_cert` 表 + `oauth.device.cert` 方法"更直观，但需要走 ADR 修改 schema 与 catalog，已被 ADR-0003 否决：采用本节的无状态证书 + 在线校验，`DEVICE_CERT_SIGNING_KEY_REF` 已登记到 `ids-time-config.md`；将来需要审计时可追加表，不改校验语义。

v1 证书载荷使用 CBOR map。序列号与设备公钥使用 byte string。原载荷前拼接 `mp-device-cert-v1\0` 作为 Ed25519 签名输入。外层 CBOR 包含原载荷与 64 字节签名，以无填充 base64url 传输。租户、宿主、设备和终端用户字段使用平台公开引用。有效期使用 UTC Unix 秒，签发方按设备会话到期时刻和 24 小时上限取较早者。

离线校验用受信任平台公钥复核 `kid` 和原载荷签名，然后验证 `[not_before − 60s, not_after]` 及租户、宿主范围。通过这些检查后，握手或信令调用方用证书中的设备公钥校验相应挑战签名。P2P 注册按 F5 契约传入原始 `endpoint_id` 字节。

### D-8 清单与启动检查共用发布快照读取

按 `mp-dist.md` §5 实现 `SnapshotReader`：moka 10s → Redis `mp:{tenant}:manifest:{miniapp_id}` 300s → PG 一次 JOIN（单飞）。F 内无发布写入流程，快照失效只由种子工具与测试夹具显式调用 `invalidate`；MVP1 的 `mp-release` 复用同一失效函数。`allowed_domains` 取 Host Key 环境对应的 `oauth_client`（production → `app_id`，sandbox → `app_id.sandbox`），无行时四个数组为空。

PostgreSQL 查询由 `load_release_snapshot` 在 `TenantTx` 中执行。分发角色对跨域表只有快照字段的读权限，沿用表上的租户 RLS。查询关联同租户同小程序的活动发布、版本和包，仅返回同租户的已批准宿主绑定。每个槽位从所属包的 `app.ext.minDiminaVersion` 读取版本要求，允许 stable 和 candidate 具有不同的最低版本。

快照缓存同时使用租户和小程序 ID 作为本地键，并核对 Redis 值中的两个 ID。moka 的按键计算串行化填充与本地失效。Redis 查询失败、超时或数据不匹配时读 PostgreSQL。显式失效删除共享键，再通过部署前缀下的 `mp:manifest:inval` 通知同行实例清除对应的本地条目。

### D-9 `packageUrl` 签名依赖 f4 的 `CdnSigner`

`CdnSigner` trait 与 HMAC 实现由 f4 交付（f4 第 9–10 周先做）。f3 第 8–9 周先用 `StorageBackend::generate_presigned_download_url(…, 600)` 回落实现（`mp-dist.md` §6 的未配置 CDN 分支）跑通清单；`webBaseUrl` 前缀签名在 f4 的 `sign_prefix` 就绪后接入。

### D-10 启动检查限流取契约值 30 rpm

`api-conventions.md` §5（契约级）写"`launch.check` 每设备 30 rpm"，`services/mp-dist.md` §4.2 与 `nfr` §4 写 120 rpm。按文档权威顺序取契约值 30，配置键 `DIST_LAUNCH_CHECK_RPM_PER_DEVICE` 默认 30。

### D-11 种子工具作为 `mp-server` 子命令

本 change 交付 `mp-server seed sample-app`，使用 `--package` 时一并发布示例应用。示例包取 `dimina/shared/jsapp/wx92269e3b2f304afc/wx92269e3b2f304afc.zip`，用同目录 `config.json` 的 `appId` 作为租户内 `app_alias`。命令在 development 或 staging 校验包结构和入口，再将对象写入 `packages/{tenant}/{app}/{version}.zip`。稳定发布事务按数据库状态机先写 `dev`，批准宿主绑定并创建 100% stable 发布后推进至 `online`，提交后失效发布快照。MVP 阶段的全量演示数据由 `mp-seed --profile demo|load` 跟踪。

### D-12 撤销完成通知

f5 需要在设备 / 宿主会话 / 用户撤销后断开 IM 连接。`revocation_job` 表即事件源：同步原因在事务提交后、异步原因在 worker 置 `done` 后，`PUBLISH mp:revocation {job_id, reason}`（尽力而为）；订阅方据 `job_id` 回读 `scope`。Redis 不可用时订阅方以 `device_session.revoked_at` 兜底扫描（f5 设计已采用 30s 扫描）。不另建 outbox 表，避免改 schema。

### D-13 测试目录与契约值的差异处理

`testing/strategy.md` MF-09 写清单令牌无效返回 3400，但契约修订 R38 与 `error-codes.md` 已改为 3404 `ManifestTokenInvalid`；`mp-dist.md` §14 的 L2 描述同样残留 3400。实现与测试一律按 3404 断言（错误码词典为第 1 级契约），差异已在最终报告列出，待测试文档勘误。

### D-14 租户派生密钥的一次性初始化

`TenantKeyService` 从已认证的租户 UUID 读取 `public.tenants.tenant_key_enc`。首次需要时以现有 `KmsEnvelope` 包装 32 字节随机值，通过 `mp_auth.initialize_tenant_key` 在同一租户事务范围内做条件写入。并发未写入的一方重读已保存的信封。数据库触发器拒绝覆盖或清空已有密钥。

进程内按租户合并同时的读取和初始化请求。在有界缓存中保留可清零且调试输出脱敏的密钥类型。KMS 或数据库操作失败时返回不可用。服务调用方提供已配置的 KMS key reference。

### D-15 设备身份仓储与 R4 的事务边界

登记按已认证宿主和设备摘要写入。会话签发对设备行持有共享锁，并复核刚完成验签的公钥。撤销先更新同一设备行，再读取其凭据关系并级联失效。跨域清单令牌更新由限定当前租户、宿主和目标设备的数据库函数完成，`revocation_job` 在同一事务内置为 `done`。

会话查询以单一摘要读取当前设备、宿主及绑定关系，在轮换和撤销后重新判断身份有效性。会话存储的分区仍由现有分区 worker 维护。

设备注册和清单签发使用同一笔事务。认证角色按租户和宿主取得当前状态的共享锁，再写设备行。锁顺序与清单令牌签发一致，宿主状态变更完成后注册需重新判断权限。公钥未变时复用设备行和已有会话。公钥变化时原地更新设备与清空用户绑定，复用 R4 的凭据失效逻辑，再签发新清单令牌。调用方只在事务提交后返回令牌。

### D-16 设备挑战证明与签发

设备签名的消息由 challenge 解码后的 32 字节紧接租户 canonical issuer 的 UTF-8 字节组成。issuer 来自请求 Host 匹配的有效租户授权域名，或该租户的平台默认授权域名。宿主 HMAC 负责确定请求的租户和宿主，不能用任意请求域名替代租户授权域名。

认证面从 Redis 读取挑战绑定及绝对截止时刻，用注入时钟校验有效期，并读取当前设备公钥。验签成功后在 Redis 原子比较绑定和删除记录，随后再次核对截止时刻。连接失败、绑定已变更或并发已经消费时不签发。数据库在签发事务内再次校验公钥和绑定，返回签发时对应的用户引用。宿主用户绑定同时需要有效的宿主会话关联，具体绑定流程由 8.2 跟踪。

### D-17 宿主用户及令牌事务

宿主签名确定租户与宿主。签发事务重新确认宿主为 active 且用户来源为 host，按原始宿主标识锁定或新增终端用户。并发首签复用同一个 `mp_usr_` 引用。添加可空的 `mp_user.avatar_url` 存放宿主传入的头像链接。头像文件引用继续用于平台文件。允许写入手机号的套餐在事务中按当前计划判定，存储前校验 E.164。

终端用户写入、宿主会话令牌摘要和资料变更 webhook 同事务提交。已封禁或删除的账号不能签发。签发和撤销从宿主验签使用的时钟取得当前时间。会话期限用秒输入，默认 604800，最大 2592000。只有已授权相应范围且订阅该事件的 OAuth 客户端收到资料字段变化，事件载荷使用该应用的 OpenID。

### D-18 宿主会话绑定与设备数

设备当前绑定记录具体的宿主会话 ID。宿主会话仍有效时，SDK 可以凭新的设备挑战续期，沿用设备当前用户。设备会话自己的宿主关联保留到其失效，以便独立判断旧令牌权限。换设备公钥时清空当前关联，宿主会话删除时外键清空当前关联。对既有设备从可验证的会话记录回填关联。

绑定事务先锁租户和宿主，再按用户、宿主会话、设备的顺序锁定待绑定记录。绑定前对目标用户串行统计其他 active 设备，达上限时回滚且返回 1206。签发前再次核对设备公钥和宿主会话，绑定和会话摘要一起提交。无宿主令牌时只沿用当前已认证关联，宿主用户缺少有效关联返回 3414。

### D-19 宿主会话撤销

新增撤销路径与签发使用相同的用户行作为串行化边界。绑定先读取宿主会话所属用户，再锁该用户、重新锁定并复核宿主会话，最后锁设备。撤销也先锁用户，避免它与绑定反向争用宿主会话和设备行。

撤销事务删除该用户在当前宿主的全部宿主会话，清空对应设备的绑定，吊销其设备会话及同设备、同用户的 refresh 族和访问令牌。小程序 consent 保留。发生状态变更时，同一事务写一条已完成的 R5 任务，供后续撤销通知使用。

### D-20 终端用户状态转换

状态服务在租户事务内按用户 ID 串行写入状态。封禁和删除同步执行 R2，撤销现有 consent、refresh 族、用户访问令牌、设备会话和宿主会话，并清除设备的当前用户关联。删除记录 `deleted_at`，沿用隐私删除任务的 PII 清理边界。相同状态重试不新增撤销任务，删除状态不可逆。

封禁前的宿主会话通过受限数据库函数删除，即使存量宿主当前停用。这样解封只恢复用户登录资格，旧的宿主令牌、设备令牌及小程序授权仍保持失效。状态、凭据和记录完成的 R2 任务都随调用者事务提交或回滚。缓存通知与 webhook 投递由后续任务跟踪。

### D-21 同步撤销链

R2、R4、R5 通过同一个 `RevocationChain::execute_with_effects` 入口执行。调用方先开启租户事务并锁定用户或设备，再传入类型化撤销原因。撤销链执行对应动作，写入统一的完成记录并返回受影响的凭据摘要。R5 重试仅在有凭据或绑定状态变化时记录。任务原因、范围和生效时间统一由撤销链写入，后续通知可据此定位受影响的连接。

### D-22 异步宿主封禁撤销

R8 在宿主状态变更事务中以 `host_app_suspended` 写入任务，范围含 `host_app_id`。`oauth_revocation` worker 在有效数据库租约下锁任务行，每次至多更新 1,000 个仍有效的 refresh 族及其 access token。已提交的族状态用于恢复批处理进度。最后一批撤销此宿主在任务创建时即已存在的设备会话和清单令牌，并在同一事务写 `done_at`。其他宿主及任务创建后新签发的凭据不属于该批次。

跨域清单更新通过受限数据库函数按任务 ID 查当前任务范围。同一宿主再次开放后，已撤销的凭据保持撤销。宿主封禁的管理接口与任务写入在 4.5 跟踪。

### D-23 宿主封禁状态与入队

身份服务锁住当前租户的宿主行。仅 `active → suspended` 增加修订并调用范围受限的 R8 入队函数，状态和任务共用调用方事务。任务创建时间取实际状态转换时刻，作为 worker 的凭据范围。重复设置同一状态保持幂等，已注销宿主不能重新启用。恢复为 `active` 后，已撤销的凭据仍失效。

### D-24 租户封禁撤销与清单令牌

按用户确认的认证详细设计，R7 批量撤销租户已有的 refresh 族、访问令牌与设备会话。访问令牌覆盖无 refresh 族的用户和客户端凭据。任务保留清单令牌的原状态及到期时间。分发面以当前租户状态决定清单访问。暂停期间返回 3301，解封后未过期且仍有效的原清单令牌可以继续使用。

### D-25 撤销完成通知的提交边界

`revocation_job` 首次进入 `done` 后由 PostgreSQL 发送事务内通知，载荷为任务 ID。数据库提交后才向监听器交付，回滚事务无通知。认证 worker 通过独立的 PostgreSQL 连接接收，按 ID 回查已完成的任务。在本轮数据库租约核验成功后，向当前 Redis 命名空间的 `mp:revocation` 发布 `job_id` 和 `reason`。同步撤销的完成消息也由 worker 发布。Redis 暂不可用时，IM 的会话状态扫描提供兜底。

### D-26 设备证书签发边界

签发服务先按设备会话摘要读取实时授权。受限数据库函数复用设备会话解析，按同一读取快照取设备公钥和租户 `p2p` 策略。无效会话返回 3414。未绑定终端用户或租户禁用 `p2p` 返回 1103，后者带 `p2p_disabled` 原因。签发过程只读取公开身份所需字段，并在签名之前用会话到期时间收紧证书有效期。

签发服务接收绑定到明确密钥的 Ed25519 签名能力。签发密钥 ID 从该密钥的验证公钥派生。认证服务将待签名字节交给签名提供者，保留公钥和签名输出。

本地联调使用 `KMS_BACKEND=local` 和 `DEVICE_CERT_SIGNING_KEY_REF=local:<path>`。引用指向包含 32 字节 Ed25519 种子的专用文件。加载器仅在 development 打开文件。环境变量经过通用配置层，`APP__KMS__DEVICE_CERT_SIGNING_KEY_REF` 可以覆盖。部署用托管密钥继续通过签名接口接入。

### D-27 设备证书验证公钥持久化

平台设备证书公钥沿用 `mp_auth.signing_key` 的平台级 `Ed25519` 行。显式激活新密钥时，仓储在同一事务内把旧 current 转为 retired 并记录 UTC 轮换时刻。并发操作通过数据库事务锁排序，同一当前密钥的重试保留原有激活时间。公钥输出采用 OKP JWK，`alg` 按 RFC 9864 使用 `Ed25519`，包含当前公钥和退役后 24 小时内的公钥。签发密钥引用只保留在受限仓储中。 [RFC 9864](https://www.rfc-editor.org/rfc/rfc9864.html#section-2.2)

公钥通过已有匿名 `oauth.jwks` 方法发布。授权域沿用有效自定义域优先的规则。响应提供该 issuer 可用的 OAuth RSA 公钥和平台设备证书公钥。JWT 专属密钥存在时读取本租户范围，其他路径使用共享公钥。输出按 key 类型明确投影公开字段。

### D-28 设备证书在线授权

在线校验接收已验签的证书。租户事务检查设备、公钥、用户、宿主、租户和宿主会话的当前状态。对于已有撤销原因，使用同一租户撤销任务的范围和时间防止旧证书在恢复或重新绑定时重新有效。证书序列号仍为随机值，不增加逐证书存储。

证书签发时间使用 UTC 秒。若匹配的撤销任务恰好落在签发所在秒，签发入口返回可重试的授权依赖错误。下一秒根据新会话签发，避免同一秒中轮换前后的证书无法区分。

进程按完整已验签载荷缓存状态。结果从开始读取起最多可复用 5 秒，证书先到期时立即拒绝。读取超时或数据库错误返回可重试失败。

部署可为状态服务注入同源物理只读副本。缓存刷新时先从主库获取 WAL 位置。副本已回放到该位置时在副本查询，否则回主库，避免把落后副本的旧状态缓存 5 秒。签发仍使用主库授权。 [PostgreSQL 17 WAL 与恢复函数](https://www.postgresql.org/docs/17/functions-admin.html#FUNCTIONS-RECOVERY-CONTROL)

### D-29 清单令牌正缓存

Redis 按令牌摘要保存租户、宿主、设备和到期时间，期限最多 60 秒并受已确认到期时刻约束。命中后以摘要和全部绑定字段确认数据库中的实时状态，省去重复解析设备归属。Redis 失效、缓存内容变更或绑定未匹配时，按摘要走完整鉴权并返回原有公开错误码。命中指标仅在数据库确认后累加。

HTTP 轮换在设备锁下取得旧令牌摘要。设备换钥与 R8 宿主封禁从撤销写入取得受影响的未过期摘要，R8 使用任务创建时刻划定范围。调用方在事务提交后按精确键删除。并发请求可能写入旧绑定，Redis 也可能暂时不可用，每次鉴权仍以数据库确认为准。租户暂停由实时租户状态控制，解封后继续使用尚在原有效期内的清单令牌。

### D-30 设备会话正缓存

OAuth 会话检查和 IM 凭据兑换共用设备会话验证器。Redis 在部署命名空间内以 `mp:dv:{hash}` 保存已确认的会话绑定。有效期取 60 秒、令牌剩余时间和自签发起 24 小时的剩余时间中的最短值，命中时租户、宿主、设备、用户、宿主会话及会话时间仍由 PostgreSQL 确认。Redis 缺失、错误或绑定失配时直接按摘要查询当前状态。

设备换钥在撤销事务内收集受影响会话的摘要，提交后按精确键删除。事务回滚保留绑定。若先前请求在提交后写回旧绑定，数据库会拒绝该会话，验证器比较并删除读到的旧值。

显式设备吊销由 `DeviceRevocationService` 执行同样的 R4 事务，在提交后同步删除清单令牌、设备会话和访问令牌的缓存键。该服务在共享缓存清除完成后返回，独立 Auth 应用仍以 PostgreSQL 的实时状态确认会话。

原生设备登出和 R5 宿主用户撤销从同一事务取得受影响的会话摘要。登出限定当前设备，R5 限定已验签宿主和目标用户。R7 与 R8 在最后一批事务内撤销各自范围中任务创建前的设备会话，提交后删除对应缓存。R7 保留清单令牌缓存。撤销回滚时保留缓存，清除超时由设备会话的实时数据库确认兜底。

原生注册和登录在签发新会话的绑定事务中收集同一设备的旧匿名会话摘要。注册或登录成功响应前删除这些缓存。R2 由终端用户服务在事务提交后删除目标账号的设备会话键，解封仍须使用新会话。

### D-31 UserInfo 访问令牌正缓存与撤销

UserInfo 以 `mp:at:{hash}` 保存已验证的租户和到期时间。Redis 有效期取 60 秒与令牌剩余时间的较短值。命中后先解析当前请求的签发域，再在 PostgreSQL 确认令牌唯一、到期时间一致且授权仍有效。资料投影按实时权限执行，并在返回前提交所需审计。Redis 中的绑定内容失配时按摘要完整鉴权。

R1 用户撤销和租户管理员撤销从实际写入返回受影响的访问令牌摘要。API 在撤销与 webhook 同事务提交后删除对应键。租户控制台的审计和幂等回执也在该事务提交，缓存摘要仅供提交后的服务使用。回滚保留缓存。

R2 终端用户服务在封禁或删除事务提交后删除目标用户的设备会话与访问令牌键。R7、R8 从每批刷新族撤销和最后一批补扫分别收集实际撤销的访问令牌摘要，在相应事务提交后删除。补扫仍按既有租户、宿主和任务创建时间确定范围。Redis 删除以独立键命令并发执行，适用于分布在多个槽位的键。

R4 设备换钥与原生设备登出在同一设备级更新中取得访问令牌和设备会话摘要。R5 宿主用户撤销按宿主和用户限制刷新族，从实际更新取得访问令牌摘要。三个入口均在提交后由现有缓存清理流程删除精确键，作用域内已经过期的访问令牌只更新撤销状态。

SDK 与机密客户端的授权码重放和刷新令牌重用将新撤销且未过期的访问令牌摘要随拒绝结果返回。授权码重放以租户和原授权码为作用域，刷新令牌重用以租户和刷新族为作用域。HTTP 层等待事务提交后清除对应正缓存，再返回既有拒绝码。

## Risks / Trade-offs

- [Casbin 域迁移遗漏旧行导致权限丢失] → 无法映射即迁移失败（失败关闭）；CT-04 用旧格式 fixture 跑迁移后断言无非 UUID、非 `*` 域值。
- [KMS 不可用导致签名中间件无法解密 `sign_key`] → 进程内 5 分钟缓存覆盖短暂故障；冷启动时 KMS 不可用 → 分发面 1003 并告警，不降级为跳过验签。
- [Redis 不可用时重放检查跳过] → 窗口 ±300s 限制重放面；指标告警 `mp_host_sig_replay_check_skipped_total > 0` 持续 5 分钟。
- [设备证书在线校验增加 IM 信令延迟] → 状态检查走只读副本 + 5s 进程缓存，单次 ≤ 5ms；吊销时延上限即 5s。
- [`tenant_key` 首次生成并发] → `UPDATE tenants SET tenant_key_enc = $1 WHERE id = $2 AND tenant_key_enc IS NULL RETURNING`，失败方重读。
- [撤销链大宿主批量吊销耗时] → R8 走 worker 每批 1000 族；同步原因只涉及单设备 / 单用户，规模有界。
- [种子工具误在生产运行] → 子命令在加载数据库连接前检查 `RUN_MODE`，非 development / staging 立即退出；集成测试覆盖 production 拒绝且库内无新增行。

## Migration Plan

1. 依赖 f2 的 DDL 迁移。控制台会话使用增量迁移 `0067_console_refresh_sessions`，Casbin 域名转换由 `0001b_casbin_domain_uuid` 跟踪。迁移记录在 `migrations.lock.json`。
2. 先部署增量迁移，再部署启用新控制台认证的 `mp-server`。旧控制台客户端在切换后重新登录。
3. 回滚：`0001b` 的 down 迁移按 `tenants.id → tenants.domain` 反向改写；服务回滚到 f2 版本即可，分发面在 F 无外部宿主。
4. 新增配置：`JWT_SECRET_DEV/TENANT/OPS`、`HOST_SIGN_WINDOW_SECS`、`HOST_SIG_REPLAY_TTL_SECS`、`KMS_HOST_KEY_WRAP_REF`、`DEVICE_CERT_SIGNING_KEY_REF`、`MANIFEST_TOKEN_TTL_DAYS`、`MANIFEST_TOKEN_OVERLAP_DAYS`、`DIST_MANIFEST_RPM_PER_{TOKEN,IP,HOST}`、`DIST_LAUNCH_CHECK_RPM_PER_DEVICE`、`LAUNCH_TICKET_TTL_HOURS`，写入 `config/default.toml` 与部署文档样例。

## Open Questions

- 设备证书的 CBOR 字段编号与 SDK 侧解析库选择（`ciborium` / Kotlin `cbor`）可在 f5 / f6 联调时确定，不影响服务端校验语义。
- `oauth.device.challenge` 的 Redis 键 `mp:devch:{challenge}` 在 Redis 不可用时是否回落 PG 临时表：F 内按"Redis 必选"返回 1003，MVP4 加固阶段再评估。
