# Tasks

## 1. 基础设施接入：配置、KMS 包装与令牌工具（第 4 周，BE2）

- [x] 1.1 在 `config/default.toml` 与 `AppConfig` 增加 design.md「Migration Plan」第 4 步列出的配置键及默认值，`JWT_SECRET_*` < 32 字节时启动失败；依赖：f2 任务 3.3；验证：`config_load_test` 中 `should_fail_startup_when_jwt_secret_shorter_than_32_bytes` 通过
  - 2026-12-03 已接入三面的独立密钥配置。16 项配置合同通过，使用实际服务进程验证 16 字节运营密钥在监听端口前报出 `JWT_SECRET_OPS` 并以 1 退出。清单令牌和启动票据等其余运行配置继续跟踪。
  - 2026-12-04 本地 PostgreSQL、Redis 与实际 API 验证注册 9 天、轮换签发 11 天并将旧令牌缩至 5 天重叠、启动票据 6 小时、每设备第 23 次启动检查返回 429。46 项通过，包括短 JWT 密钥拒绝、原有默认值和授权范围。迁移 `0090` 兼容旧 SQL 签名，核心迁移往返验证通过。 [验收快照](../../../docs/handoff/TASK-SNAPSHOT-2026-12-04-f3-distribution-config.md)
- [x] 1.2 实现 `mp-kernel::ids` 的不透明令牌工具 `OpaqueToken::{generate(prefix), hash()}`（32 字节 CSPRNG、无填充 base64url、SHA-256），覆盖 `mpcr_/mpdv_/mpmt_/mplt_/mphu_` 前缀；验证：L0 用例断言格式正则与 hash 稳定，`cargo test -p mp-kernel ids::` 通过
  - 五种前缀通过格式和 32 字节解码检查。完整令牌的 SHA-256 与独立向量一致。内存使用可清零缓冲区，`Debug` 输出固定脱敏标记。
- [x] 1.3 实现 `KmsEnvelope` trait 与 `local` 后端（仅 `RUN_MODE=development`，文件密钥），提供 `wrap/unwrap`；验证：L0 往返测试通过，`RUN_MODE=production` 选 `local` 时启动失败的测试通过
  - 32 字节文件密钥通过 AES-256-GCM 封装，认证密钥引用。L0 覆盖重新加载文件后的往返、篡改、错误引用和错误密钥。真实服务进程在 production、staging、test 和非开发 CLI 环境下以 2 退出。
- [x] 1.4 新增 `Clock` 注入点并在本 change 所有 TTL 判断中使用；验证：检查现有 F3 身份、认证、分发入口与仓储，直接读取系统 UTC 的位置仅为 `SystemClock` 实现
  - 2026-12-04 补齐宿主会话签发及撤销、Host Key 的 168 小时宽限、设备挑战兑换三处时钟接入。本地 PostgreSQL 和 Redis 7 的 45 项合同通过。推进服务时钟到 Redis 保存的截止瞬间，正确签名的挑战返回 3411。 [验收快照](../../../docs/handoff/TASK-SNAPSHOT-2026-12-04-f3-credential-clock.md)

## 2. 控制台认证：登录、令牌与会话（第 4–6 周，BE2）

- [x] 2.1 改写 `services/auth.rs` 的 `Claims` 与 `Audience`（去 IM 字段，加 `aud/kind/sid/mfa`），实现 `from_path_prefix`、按面密钥与 TTL，作为 f2 Auth 中间件的验证器实现；依赖：f2 任务 5.9；验证：L0 `should_reject_dev_token_on_tenant_surface` 返回 1102 通过
  - 2026-12-03 已实现控制台 JWT 编解码和认证适配器。实际签发的开发者 JWT 在租户面返回 HTTP 401 / 1102，且不会进入会话查询。三面独立验签、有效期、系统租户边界及会话拒绝通过。本阶段使用测试会话目录，生产入口随 2.5 的会话存储和 2.7 的 MFA 接入。
- [x] 2.2 实现登录算法：按面查用户、argon2id、`kind`↔`aud` 匹配、用户与租户状态判定（含 dev 面 pending 例外）；验证：L2 `it_console_login` 覆盖 1100（类型不匹配与口令错误响应体相同）、1200、1301、1303、1300
  - 2026-12-03 按正式目录挂载三面登录 HTTP 路由，以受限 PG17 账号验证权限和口令、同一请求 ID 下的 1100 响应一致性、租户状态错误、Dev pending、签发前口令变更拒绝以及真实 JWT 验证。测试注入登录策略，生产入口随 2.3、2.5、2.7 接入。
- [x] 2.3 接入 `sign_in_throttle`：≥5 次需 captcha、≥10 次锁 15 分钟、成功清零；验证：L2 `should_lock_15_minutes_after_10_failures` 用可推进时钟通过
  - 2026-12-03 受限 PG17 HTTP 合同验证两份服务共享计数、并发口令尝试、验证码拒绝、899/900 秒边界、正确口令在锁期拒绝、与签发同事务清零及写入失败回滚。验证码验证走显式提供方接口，本地验收使用测试提供方。
- [x] 2.4 refresh 改为 `mpcr_` 不透明串：签发、单飞轮换、空闲 / 绝对期限、重用吊销会话；验证：L1 `console_refresh_postgres_contract_test` 含重用旧 refresh → 1102 且整会话失效、库内无明文
  - 2026-12-03 受限 PG17 登录验收同一 `sid` 轮换、跨面拒绝、并发只产生一个新令牌、写入失败回滚及三面空闲或绝对截止时间。真实 JWT 验签接入持久会话目录，重用后立即返回 1102。控制台登录和正式 HTTP 入口随 2.2、2.5、2.7 联调。
- [x] 2.5 Auth 中间件校验 `sid` 会话存在性并加 Redis `revoked:sid` 负缓存 60s；`auth.logout`、`auth.password.change`、账号禁用吊销会话；验证：L2 `should_reject_access_token_within_60s_after_logout` 通过
  - JWT 认证适配器可查询持久化会话并验证同面、租户、账号、公开标识和 MFA 状态。正式进程接线、负缓存以及登出、改密和账号操作继续跟踪。
  - 2026-12-03 三面控制台登出和 60 秒 Redis 撤销缓存已接入会话目录。本地 HTTP 合同验证受限会话可登出、旧 access/refresh 令牌立即失效、写入回滚、缓存不可用回退 PostgreSQL，以及 MFA 状态变更只使旧令牌失效。改密、账号禁用与生产装配继续跟踪。
  - 2026-12-03 三面改密路由接收 `{old, new}`，在同一 PostgreSQL 事务中更新散列并吊销其他会话。受限 PG17 HTTP 合同覆盖错误旧口令、写入失败回滚、并发改密只提交一次、当前会话继续访问和刷新，以及其他会话的 access/refresh 立即失效。账号禁用与生产装配继续跟踪。
  - 2026-12-03 迁移 `0076` 在账号禁用或软删除的同一事务内吊销该账号全部控制台会话，也处理存量禁用账号。受限 PG17 合同覆盖账号回滚、恢复后旧 access/refresh 保持失效、重新登录以及跨租户隔离。生产进程装配继续跟踪。
  - 2026-12-03 正式 API 进程共用三面 JWT、PostgreSQL 会话、Redis 撤销缓存和 KMS MFA。实际二进制经本地 Docker PostgreSQL、Redis 和回环验证码网关验证五次失败后的验证码、刷新轮换、跨面拒绝、登出后 access/refresh 失效、运营 TOTP 登记及恢复码登录。控制台审计在 2.9 跟踪。
- [x] 2.6 实现每面并发会话上限（10/5/2）与最旧会话下线；验证：L1 用例 `should_evict_oldest_session_when_ops_third_login` 通过
  - 2026-12-03 受限 PG17 验证运营第三次签发吊销最早会话，即使该会话刚刷新。三面并发签发保留 10、5、2 个有效会话，空闲过期会话和其他账号保持各自的状态，首代摘要写入失败会回滚淘汰。
- [x] 2.7 MFA：登录路径 `mfa_challenge`（5 分钟）与 1104、`mfa=false` 受限会话放行白名单；验证：L2 `should_restrict_session_when_mfa_not_enrolled` 断言 `auth.menu` 1103、`auth.mfa.enroll` 200
  - 2026-12-03 已实现白名单和受限 PG 会话目录的实时角色规则。覆盖运营菜单 1103、白名单入口及相邻路径拒绝、租户角色继承和自定义必需角色、开发组织状态变化以及账号启用 MFA 后的现有凭据。登记处理器和登录挑战继续跟踪。
  - 2026-12-03 已实现口令校验后的登录挑战，正式目录路由在已登记账号缺少 TOTP 时返回 1104 和挑战 ID。本地 PG17 验证并发复用、299/300 秒边界及挑战阶段无会话。MFA 登记处理器与真实 TOTP 验证继续跟踪。
  - 2026-12-03 本地 Docker PostgreSQL、Redis 和开发 KMS 验证了运营真实口令登录、菜单 1103、登记 200 和待确认状态。登记响应包含二维码 URI 和十个恢复码，待确认状态按租户与会话隔离。
- [x] 2.8 实现 `auth.mfa.enroll/verify/disable`（RFC 6238 ±1 步、5 次作废、10 个恢复码 argon2、`mfa_secret_enc` KMS 加密、Owner / Operator 不可自行关闭）；验证：L0 TOTP RFC 6238 附录 B 向量与 ±1 步用例、恢复码一次性用例通过
  - 2026-12-03 登录路由已接入 KMS 信封 TOTP 校验。覆盖 RFC 6238 SHA-1 附录 B 向量、时间窗口、五次作废、并发重放与签发失败回滚。登记、恢复码、独立验证、停用接口及生产接线继续跟踪。
  - 2026-12-03 三面登记入口已生成待确认挑战、密钥 URI 与十个独立的 Argon2id 恢复码哈希。登记确认、恢复码消费和停用继续跟踪。
  - 2026-12-03 本地三面目录接入登记确认处理器。运营 HTTP 验证已覆盖五次作废、过期、会话隔离、替换挑战、±1 步、事务回滚、签发同一 `sid` 的 `mfa=true` token 及旧 token 立即失效。恢复码消费、登录挑战独立验证和停用继续跟踪。
  - 2026-12-03 登录挑战验证已接入三面路由，支持 TOTP 和一次性恢复码。PG17 HTTP 合同覆盖跨面及跨租户域拒绝、口令变更作废、并发只签发一次与签发失败回滚。停用接口和生产接线继续跟踪。
  - 2026-12-03 停用接口已在三面挂载。本地 PG17 与 KMS 验证运营、继承 Owner 和活跃开发组织 Owner 拒绝、当前口令与未使用 TOTP 校验、五次失败作废、事务回滚、凭据清除及会话撤销。生产运行时装配在 2.5 跟踪。
- [x] 2.9 三面登录、刷新、登出、MFA 写审计 `auth.*`（审计后端随 f2 的 backend 复制在第 2 周可用）；验证：L2 断言登录后 `audit_log` 有 `auth.login` 行且无口令字段
  - 2026-12-03 三面控制台通过现有事务审计写入 AUTH 事件。真实进程在本地 PG17、Redis 与回环验证码网关验证三面登录、刷新和登出、MFA 登记、验证与停用、匿名失败及锁定。审计仅保存结果码及认证元数据。注入刷新审计失败时会话和令牌轮换回滚，原刷新令牌可重试。登录分析事件由 9.5 跟踪。
- [x] 2.10 清零 `docs/migration/tenant-predicate-backlog.md` 中 f3 负责的条目：`DieselUserRepository`、`DieselAuthRefreshSessionRepository`、`DieselAuthSessionOutboxRepository` 的全部方法在 `TenantTx::run`（带 `tenant_id` 谓词）或 `TenantTx::run_system` 中执行（用户决定 2026-11-02，f2 任务 7.5 方案 C）；依赖：f2 任务 7.3、7.4；验证：三个仓储的 postgres 契约测试各含一条覆盖全部方法的 `assert_tenant_predicate!` 用例且通过，backlog 的 f3 小节为空
  - 2026-12-03 核心用户仓储已接入租户事务。受限 PG17 角色验收覆盖精确旧账号解析、同名租户隔离、运营全局分页、重命名冲突、软删除和复用连接的 RLS 状态。刷新会话和会话 outbox 仍待改造。
  - 2026-12-03 旧刷新会话仓储已接入租户事务，并对兼容哈希、前缀及用户查询限制归属解析。受限 PG17 角色通过全部方法的谓词检查、跨租户哈希冲突、歧义前缀和历史账号归属用例。会话 outbox 继续跟踪。
  - 2026-12-03 会话 outbox 撤销及投递意图写入同一租户事务。PG17 验证三个仓储的全部方法谓词、worker 权限、跨租户认领、重试和租约失效，相关五套合同共 23 项通过。本地 JetStream 双节点送达和三个独立进程的持久化重试通过。F3 租户谓词 backlog 清零。

## 3. Casbin 租户域、菜单与按钮码（第 5–6 周，BE2）

- [x] 3.1 编写数据迁移 `0001b_casbin_domain_uuid`（up 改写域名为 UUID，存在无法映射值时整体失败；down 反向），登记 `migrations.lock.json`；依赖：f2 任务 6.3、6.8；验证：CT-04 新增用例 `should_rewrite_domain_to_uuid_and_leave_no_text_domain` 通过
  - 2026-12-03 迁移 0080 改写各类策略和元数据中的域值，保留 `*`。PG17 验证无映射及歧义时原值全部保留，反向迁移恢复域名。从上一提交升级并往返全部 81 条核心迁移后，数据库结构指纹一致。实际 API 使用受限登录启动并验证平台规则、未生成 `default` 域及控制台登录回归。三面真实种子策略和权限元组继续由 3.2、3.3 验收。
- [x] 3.2 `resolve_casbin_domain` 改为返回 `tenant_id.to_string()`，`sub` 统一 `u:{id}`，`act` 固定 `call`；依赖：f2 任务 4.2、7.7（以真实种子复跑）；验证：CT-04 `casbin_integration_test` 三 aud 种子策略、跨域拒绝、`*` 域平台角色全部通过
  - 2026-12-03 使用 PG17 落库的实际策略复跑三面授权，包含开发者和租户跨域拒绝、平台 `*` 和角色继承。0081 转换历史数字绑定，回滚保留原已采用 `u:` 的规则。
- [x] 3.3 从 `docs/product/permissions.json` 生成种子 `p` / `g` 行并接入 `init_default_policies`（新租户）与启动期逐域执行；依赖：f1 任务 4.7、4.9（生成器与 `permissions.json` 漂移检查，G1）；验证：L1 `should_cover_every_method_id_with_at_least_one_role` 通过
  - 2026-12-03 生成物纳入现有漂移检查，隔离探针确认改动会被拒绝并点名文件。所有 Casbin 方法都有种子角色。实际 API 使用受限账号补齐空租户域，新租户策略写入失败时建档一并回滚，重试后生效。相关 46 项本地合同通过。
- [x] 3.4 实现 `auth.user_info`（`buttons[]`、dev 面全部 `dev.*` 与 `orgs[].my_role`）与 `auth.menu`（按 `surface` 与 `permission_code` 过滤）；验证：L2 `should_hide_settings_menu_for_tenant_reviewer` 与开发者 `orgs` 用例通过
  - 2026-12-03 本地 PG17、Redis 与实际 API 验证三面资料和菜单，覆盖审核员按钮码、嵌套菜单、跨面与跨租户过滤、i18n 摘要更新、开发者 Owner/Viewer 分属两个组织及 MFA 前后、运营指定租户时保持账号主体。19 项合同通过，路由清单核对六个挂载项。
- [x] 3.5 策略变更广播 `mp:casbin:reload` 与 Redis 不可用时 30s 指纹轮询重载；验证：L2 双 enforcer 实例测试 `should_reload_policy_within_30s_when_redis_down` 通过
  - 2026-12-03 本地 PG17、Redis 与两个实际 API 实例验证提交后 5 秒内广播授权并同步，删除角色后 5 秒内撤回权限。断开 Redis 后原地更新角色绑定，30 秒内同步 `tenant.audit.list` 权限码并放行原先拒绝的租户收件箱请求。审计查询 HTTP 接口由 MVP2 跟踪。4 组共 39 项测试通过，84 条核心迁移通过往返校验。
- [x] 3.6 更新 `menu/seeds` 为三控制台菜单 key 并提供 dev / tenant / ops 三个种子账号（口令 `local_dev_only`，仅 development）；依赖：f8 任务 1.7（菜单 key 清单）；验证：f8 三控制台以种子账号登录并拉到 `auth.menu` 非空树（手工联调记录附 PR）
  - 2026-12-03 `seed console-demo` 已接入。[开发者](../../../web/apps/developer/menu-keys.json)、[租户](../../../web/apps/tenant/menu-keys.json) 和 [运营](../../../web/apps/operations/menu-keys.json) 的 75 条路由与种子逐项对齐，其中 58 条动态菜单入库。三个账号在本地 PG17、Redis 与实际 API 进程中登录并获得非空菜单，开发者和运营完成 MFA。7 项回归通过，覆盖并发重跑、跨面拒绝、菜单冲突回滚与非 development 拒绝。F8 浏览器到 SDK 登录和动态菜单接线由 4.3、5.1–5.3、6.1–6.2 跟踪，PR 记录待附。 [验收快照](../../../docs/handoff/TASK-SNAPSHOT-2026-12-03-f3-console-demo-seed.md)
  - 2026-12-04 原三账号与新增四账号均通过 F8 浏览器联调，三面均取得非空 `auth.menu`。本轮复跑实际 API 种子合同和三端菜单 key 测试。草稿 PR #3 已附真实联调记录并引用三份菜单清单。 [真实登录验收](../../../docs/handoff/TASK-SNAPSHOT-2026-12-04-f8-console-live-login.md) · [评审记录](https://github.com/bingocatlion/miniApp/pull/3)

## 4. 宿主 App 与 Host Key 服务（第 6–7 周，BE2）

- [x] 4.1 实现 `HostAppRepository` 与 diesel 实现（`host_app`、`host_app_key`、`host_app_admin`）；验证：CT-07 `host_app_repository_postgres_contract_test` 含 RLS 三个共有用例与 rotating 期双 key 可查通过
  - PG17 使用实际应用角色验证三张表的九项 RLS 共有用例、管理员租户绑定及外层回滚。分发角色通过 0031 精确查找一个 KMS 信封，轮换期内两把密钥均能验签，过期或吊销后查不到。分发角色直接读取密钥表被拒，SQL 探针确认绑定参数脱敏。
- [x] 4.2 实现 `HostAppService::create`（`QuotaGuard` `max_host_apps`）与 `create_key`（`hk_` + 24 base32、secret 一次性返回、argon2id、HKDF `mp-host-sign-v1` 派生并 KMS 包装）；`max_host_apps` 按 `mp-saas.md` §4 以实时 COUNT 校验（`QuotaGuard` 由 MVP2 接管）；验证：L0 HKDF 固定向量与 L1 `should_return_1304_when_active_key_exists` 通过
  - PG17 验证租户锁内实时计数、同环境并发签发仅成功一次、套餐选择、Argon2id 与 KMS 解封及失败无残留。重复签发返回 1304。HKDF 固定向量与独立参考实现一致。
- [x] 4.3 实现 `rotate_key`（旧 active → rotating +7d、旧 rotating 立即 revoked）与 `revoke_key`（删 `mp:hostkey:*`、广播 `mp:hostkey:evict`）；验证：L1 `should_revoke_previous_rotating_when_rotating_again` 通过
  - PG17 验证 168 小时宽限、连续轮换、撤销重试、另一环境隔离和插入失败回滚。Redis 验证共享缓存删除及 UUID 通知。Redis 不响应时保留 PostgreSQL 已提交结果并计量。
- [x] 4.4 实现 `host_key_expirer` worker（租约，`rotating AND expires_at < now` → revoked + 审计）；依赖：f2 任务 10.1–10.4；验证：可推进时钟 L2 用例 7 天后旧 key 请求返回 3400
  - PG17 和 Redis 验证审计回滚、租约栅栏和提交后失效。Actix 测试资源使用实际签名中间件和受限分发登录，七天后旧密钥返回 HTTP 401 和 3400，新密钥继续通过。
- [x] 4.5 实现 `suspend/unsuspend` 并在封禁事务内写 `reason='host_app_suspended'` 的 `revocation_job` 行（执行见任务 9.2）；验证：L1 断言封禁后存在 pending 任务、事务回滚时无任务行；端到端 3403 / 3404 由任务 11.1 覆盖
  - 受限 PG17 验证跨租户拒绝、并发仅入队一次及状态与任务同事务回滚。实际 worker 消费后恢复宿主，原清单令牌保持撤销。
- [x] 4.6 宿主与 key 操作写 SECRET / STATE 类审计且只含 key id 与掩码；验证：本地 PostgreSQL 宿主合同、种子幂等与 CT-27 凭据脱敏通过，参见 [验证快照](../../../docs/handoff/TASK-SNAPSHOT-2026-12-04-f3-host-key-audit.md)

## 5. 分发面 HMAC 签名中间件（第 6–7 周，BE2）

- [x] 5.1 搬入 `hostim-conformance/src/signature.rs` 的 `sign/verify/constant_time_eq`，改为本平台规范串（query 排序、RFC 3986、排除 `sign`、空 body）；验证：L0 固定向量与 `openssl dgst -sha256 -hmac` 对照脚本 `scripts/dd/host-sign-vector.sh` 输出一致
  - 本机缺少参考源文件，按平台规范实现规范串并直接复用现有 HMAC 库的常量时间验签。三个共享向量由 Rust 与 OpenSSL 独立对照通过，覆盖 GET 查询、POST 头签名输入与空 body。另验证请求字段修改、密钥错误、查询乱码及 MAC 编码错误。
- [x] 5.2 实现 `HostSignatureMiddleware` 步骤 1–4（key 查找与 60s 元数据缓存、进程内 5 分钟 `sign_key` 缓存、±300s 窗口、1 MiB body 上限）；验证：L0 `should_accept_ts_exactly_300s_old` 与 `should_reject_301s_with_reason_stale` 通过
  - 实际 HTTP 资源验证 PostgreSQL 查找、KMS 解封、原始正文验签与 1 MiB 边界。±300 秒通过，±301 秒与非整数字符串返回 3401 `stale`。Redis 验证 60 秒 TTL、同行清除本地材料及漏收通知后照常拒绝已吊销密钥。
- [x] 5.3 实现重放缓存 `mp:hostsig:{sign}` NX EX 600 与 Redis 不可用时跳过计数；验证：L2 `should_reject_replay_with_reason_replay` 与 `should_skip_replay_check_and_count_when_redis_down` 通过
  - 真实 Redis 验证篡改正文不写标记、相同签名并发仅一次成功和 600 秒 TTL。主动断连后请求仍通过 HMAC 校验，跳过计数增一。
- [x] 5.4 注入 `HostContext` 与租户上下文，按路由属性处理租户 suspended（`launch.check` 透传，其余 1301），宿主 suspended 3403，`last_used_at` 每分钟最多一次；依赖：f2 任务 5.10；验证：L2 中间件用例覆盖 3400 / 3401 / 3403 / 1301 与 RLS 租户来源
  - 2026-11-25 实际签名资源和受限 PostgreSQL 角色验证可信上下文与 RLS。Redis 签名材料缓存命中时，当前宿主与租户状态仍由 PG 判定。使用时间在精确 60 秒恢复更新。正式 `launch.check` 业务接线在 12.2 跟踪。
- [x] 5.5 输出 `mp_host_signature_failures_total` 指标与失败 100% / 成功 1% 采样日志；验证：`/metrics` 抓取断言计数增加且 `audit_log` 无新增
  - 2026-12-04 PostgreSQL、Redis 和实际中间件回归 18/18。一次未知密钥和十次签名拒绝使 `/metrics` 增加 11，期间成功验签未增加该计数，审计表行数一致。 [验收回执](../../../docs/handoff/TASK-SNAPSHOT-2026-12-04-f3-host-signature-observability.md)

## 6. tenant_key 与稳定派生（第 7 周，BE2）

- [x] 6.1 实现 `TenantKeyService::get_or_init`（KMS 信封、`WHERE tenant_key_enc IS NULL` 条件写、进程内缓存）；验证：L1 `should_generate_tenant_key_once_under_10_concurrent_callers` 通过
  - 2026-11-25 两实例在真实 PG17 与开发 KMS 上并发初始化，10 个请求返回同一密钥。测试覆盖重启重读、不同租户、解封失败、调试输出脱敏以及跨租户、直接修改和覆盖拒绝。
- [x] 6.2 实现 `device_hash`、`openid`、`unionid` 派生（`dev\0`/`oid\0`/`uid\0` 域分隔、`o_`/`u_` + 26 base32）与 `openid_mapping`、`unionid_mapping` 首次写入；验证：L0 golden 向量与 `should_differ_across_domain_prefixes`、L1 反查表幂等用例通过
  - 2026-11-25 HMAC golden 向量经独立计算核对。受限 PG17 的四路并发仅保存一行，反查受租户、目标和用户状态约束，历史标识继续有效。
- [x] 6.3 实现 `mp_usr_` `user_ref` 编解码并在所有对外 DTO 中替换内部 uuid；验证：L0 往返测试与 L2 响应体断言不含 uuid 原文
  - 2026-11-25 编解码通过固定向量。会话签发和查询使用同一公开用户引用，SEQ-09 的响应断言排除内部 UUID 原文。

## 7. 设备注册与设备会话（第 7–8 周，BE2）

- [x] 7.1 实现 `DeviceKeyRepository` 与 `DeviceSessionRepository`（日分区写入）；依赖：f2 任务 6.5、11.4；验证：CT-18、CT-33 契约测试通过
  - PG17 的 CT-18 覆盖并发登记、过时元数据保护、宿主隔离和 R4 级联回滚与幂等。CT-33 覆盖 `mpdv_` 摘要、UTC 日分区、到期以及设备与宿主会话失效。
- [x] 7.2 实现 `ManifestTokenRepository`（只存 hash、按设备索引）与签发函数；验证：CT-31 `manifest_token_repository_postgres_contract_test` 通过
  - 受限 PG17 登录的七项 CT-31 契约通过。覆盖只存摘要、首签和轮换随调用事务回滚、最多七天并存、同时间签发顺序、并发轮换、精确到期以及宿主和设备撤销。点查按单一摘要解析状态，HTTP 鉴权与签名接线在 11.1 和 11.7 跟踪。
- [x] 7.3 实现 `dist.device.register`（公钥与 platform 校验、三分支 upsert、同事务签发首个清单令牌）；验证：L2 `should_be_idempotent_when_same_public_key` 与 1001 用例通过
  - 2026-11-25 正式 API 进程与受限 PG17 登录验证首签、同公钥重试、公钥替换、错误字段 1001、原始正文验签及设备 HMAC 持久化。真实 Redis 验证原请求重放返回 3401。
- [x] 7.4 实现换公钥分支：原地更新、`user_id=NULL`、R4 令牌动作；验证：L2 `should_revoke_tokens_when_public_key_changes` 断言旧设备会话 3414、旧清单令牌 3404 `revoked`
  - 实际注册、清单及会话 HTTP 链路确认换钥原地更新，同一设备获得新清单令牌，旧设备会话返回 3414，两枚旧清单令牌均返回 3404 `revoked`。
- [x] 7.5 实现 `oauth.device.challenge`（Redis `mp:devch:{challenge}` 60s、`device_unknown` 3400）；验证：L2 跨宿主设备用例返回 3400
  - 2026-11-25 独立认证进程使用受限 PG17 登录签发，既有设备的宿主获得 32 字节挑战，同租户另一宿主返回 3400 `device_unknown`。真实 Redis 验证环境命名空间、设备绑定与 60 秒 TTL。
- [x] 7.6 实现 `oauth.device.session`（Ed25519 校验 `challenge ‖ issuer`、原子比较并消费挑战、3411 reason、`mpdv_` 24h）；验证：L2 挑战重用、61 秒超时、签名错误三个用例通过
  - 0057 在签发事务中持久化已验签 Host Key 的环境。存量为空，现有会话解析保持兼容。 [ADR-0011](../../../docs/adr/0011-device-session-host-key-environment.md)
  - 2026-11-25 实际认证进程验证错误签名、并发消费只成功一次、重用和 Redis 到期后的 3411，以及 24 小时签发。宿主令牌换用户绑定在 8.2 跟踪。
- [x] 7.7 实现 `DeviceSession` 中间件（3414：吊销 / 过期 / 设备吊销 / 宿主会话失效）与 `oauth.session.me`；验证：L2 `should_return_3414_when_session_expired_by_1s` 通过
  - 认证面以请求摘要查询 PostgreSQL 当前状态并注入已验证上下文。定时钟 HTTP 用例验证到期前一秒成功、到期后一秒返回 3414。换钥、设备和已关联宿主会话吊销通过实际接口及 PG17 契约。
- [x] 7.8 绑定用户时检查 `max_devices_per_user`（不计本设备）→ 1206；验证：L2 第 11 台设备 1206 与已绑定设备续期成功两个用例通过
  - 2026-11-25 PG17 两个并发请求争用第十个名额，只有一个绑定成功。已绑定的设备续期成功，正式 HTTP 信封继续验收。
  - 实际认证进程验证第 11 台设备返回 1206 且保持未绑定。已绑定设备带宿主令牌及沿用有效关联的续期均通过。

## 8. 宿主会话与终端用户映射（第 8 周，BE2）

- [x] 8.1 实现 `dist.host_sessions.issue`（`user_source` 检查 1103、`host_user_id` 1–128、`mp_user` upsert、banned/deleted 1200、`auth_tier` 决定手机号存储、`mphu_` 7d 默认 / 30d 上限）；验证：L2 `it_host_session_issue` 覆盖 spec 全部场景
  - 2026-11-25 PG17 仓储阶段通过。同宿主并发首签只创建一个用户，资料更新、会话摘要和同意范围 webhook 同事务提交与回滚。
  - 正式 API 进程验证错误标识 1001、原生宿主 1103、封禁用户 1200、同用户资料修改、基础套餐手机号省略、默认 7 天和 30 天上限。
- [x] 8.2 设备会话携带 `host_user_token` 时校验宿主会话并绑定用户、记录 `host_session_id`，无效 3414；验证：L2 SEQ-09 全流程测试 `it_seq09_device_and_host_session` 通过
  - PG17 仓储验证宿主令牌所属范围、到期、设备续期以及宿主会话删除后关联清空和旧令牌失效。正式 SEQ-09 接线继续验收。
  - SEQ-09 通过实际分发、认证进程和 Redis，验证 `mphu_` 绑定、`mpdv_` 查询、错误令牌 3414 与两类续期。
- [x] 8.3 实现 `dist.host_sessions.revoke`（删宿主会话、清设备绑定、R5、保留 consent）；验证：L2 吊销后设备会话 3414 且 consent `revoked_at` 为空
  - 实际签名路由验证重复撤销、旧凭据失效和授权保留。重新登录得到相同用户引用。PG17 验证范围隔离、同事务回滚及绑定与撤销并发。
- [x] 8.4 实现终端用户 ban / delete 状态转换的服务函数并联动 R2（解封不恢复令牌）；验证：L2 `should_revoke_all_sessions_within_5s_when_user_banned` 通过
  - 受限 PG17 角色写入状态并级联撤销。独立 HTTP 连接立即返回 3414。两个设备、重复操作、事务回滚、跨租户拒绝、宿主暂停后重开及原生用户删除通过。

## 9. 撤销链基础（第 8–9 周，BE2）

- [x] 9.1 实现 `RevocationChain`：在调用方事务内写 `revocation_job`，R2/R4/R5 同步执行并置 `done`；验证：L1 `revocation_job` 用例断言同事务回滚时无任务行
  - 三类撤销通过统一入口及完成记录。受限 PG17 契约验证任务与凭据同事务提交或回滚，实际分发、认证与 Redis 复跑通过。
  - 2026-12-03 租户控制台的授权列表及 R1 已进入正式路由目录。受限 PG17 契约验证同租户 Casbin 权限、跨域拒绝、审计失败回滚、撤销后 UserInfo 拒绝、幂等重放及 webhook。测试注入已验证的控制台主体，正式登录和策略种子仍由 2.x、3.3 跟踪。
- [x] 9.2 实现 `oauth_revocation` worker 处理 R7/R8（每批 1000 族、`done_at`）；两个原因吊销设备会话，R8 同时永久吊销清单令牌；依赖：f2 任务 10.1–10.4；验证：L2 2500 族宿主封禁分 3 批完成
  - 受限 PG17 验证 R8 的 2,500 族三批撤销、旧租约拒绝和重启接续，以及 R7 的 1,001 族两批撤销、独立用户及客户端访问令牌、跨租户隔离和清单令牌保留。正式分发资源验证暂停时 3301、恢复后原令牌返回 200。
- [x] 9.3 撤销时同步删除 `mp:mt:*`、`mp:at:*`、设备会话正缓存，任务完成后 `PUBLISH mp:revocation` 通知（供 f5 IM 断连，消息体只含 `job_id` 与原因）；验证：L2 `should_not_serve_cached_session_after_revocation` 通过，订阅端收到消息
  - 完成事件已在实际 PG17 和 Redis 验证。提交后只转发任务 ID 与原因，回滚和重复完成无通知。
  - 2026-12-04 实际设备换钥与 R8 worker 已验证清单缓存提交后精确删键、回滚保留、R8 截止时间与宿主隔离。R7 保留清单令牌。 [验收记录](../../../docs/handoff/TASK-SNAPSHOT-2026-12-04-f3-manifest-revocation-cache-keys.md)
  - 2026-12-04 设备会话正缓存及换钥主动失效通过实际 API 回归。命中走实时绑定确认，回滚保留缓存，迟到写入的旧绑定仍返回 3414 并被清除。其他撤销入口的设备会话主动失效和访问令牌缓存继续验收。 [验收记录](../../../docs/handoff/TASK-SNAPSHOT-2026-12-04-f3-device-session-positive-hints.md)
  - 2026-12-04 原生登出、R5、R7 和 R8 已验证提交后删除设备会话键。原生登出、R5 和 R8 回滚保留缓存，R7 保留清单缓存。 [验收记录](../../../docs/handoff/TASK-SNAPSHOT-2026-12-04-f3-device-session-revocations.md)
  - 2026-12-04 原生账号注册、登录和 R2 封禁、删除已验证提交后删键、回滚保留及设备和用户隔离。访问令牌正缓存与撤销失效继续跟踪。 [验收记录](../../../docs/handoff/TASK-SNAPSHOT-2026-12-04-f3-native-binding-r2-session-cache.md)
  - 2026-12-04 UserInfo 已验证访问令牌正缓存的有效期和实时授权确认。用户侧与租户后台 R1 在提交后精确删键，回滚保留缓存，租户幂等重放返回原响应。其他访问令牌撤销入口与鉴权读取继续跟踪。 [验收记录](../../../docs/handoff/TASK-SNAPSHOT-2026-12-04-f3-access-token-cache-r1.md)
  - 2026-12-04 R7、R8 每批提交后删除本批的访问令牌缓存，终批覆盖补扫，回滚保留缓存。R2 封禁与删除精确清除目标用户的访问令牌键。 [验收记录](../../../docs/handoff/TASK-SNAPSHOT-2026-12-04-f3-access-token-worker-r2-cache.md)
  - 2026-12-04 R4 换钥、R5 宿主用户撤销和原生登出在成功响应前清除实际撤销的访问令牌缓存，事务回滚保留旧键。OAuth 重放与重用撤销以及剩余访问令牌鉴权入口继续跟踪。 [验收记录](../../../docs/handoff/TASK-SNAPSHOT-2026-12-04-f3-access-token-device-host-cache.md)
  - 2026-12-04 SDK 和机密客户端的授权码重放、刷新令牌重用已验证提交后精确删键及原协议错误。刷新重用通知写入失败时回滚并保留历史代次的缓存。剩余访问令牌鉴权入口继续验收。 [验收记录](../../../docs/handoff/TASK-SNAPSHOT-2026-12-04-f3-access-token-grant-replay-cache.md)
  - 2026-12-04 显式设备吊销已通过指定的双实例用例。成功返回前删除三类缓存，迟到的旧会话缓存仍返回 3414。真实 worker 将提交的 R4 任务发布给 Redis 订阅端，回滚与重复请求没有额外消息。用户授权列表、撤销用例和 UserInfo 回归通过，IM 凭据兑换的事务内鉴权路径已核对。 [验收记录](../../../docs/handoff/TASK-SNAPSHOT-2026-12-04-f3-explicit-device-revocation.md)
- [x] 9.4 在 `docs/` 运行手册补充撤销原因 → 动作对照（R2/R4/R5/R7/R8，R1/R3/R6 标注 MVP）；验证：文档链接被 `dd` 链接检查脚本通过
  - RB-13 记录凭据范围、恢复行为、只读任务核对及完成通知。详细设计链接检查通过。
- [x] 9.5 控制台登录事件写分析 outbox `ConsoleLogin`（从任务 2.9 拆出，等 outbox 就绪）；依赖：f2 任务 11.1；验证：L2 断言登录后 `analytics_outbox` 有一行 `ConsoleLogin` 且不含口令与 token
  - 2026-12-04 本地真实控制台合同 18/18。分析事件与成功会话、审计一起提交。载荷限于 `aud`、`uid_hash`，失败登录无事件。注入 outbox 错误后会话与审计回滚，重试成功。 [验收回执](../../../docs/handoff/TASK-SNAPSHOT-2026-12-04-f3-console-login-analytics.md)

## 10. 设备证书（第 8–9 周，BE2）

- [x] 10.1 实现证书结构（CBOR）与 `DeviceCertificateService::issue`（前提校验、`p2p` 禁用 1103、`not_after` ≤ min(24h, 设备会话到期)、不含 PII、KMS Ed25519 签名、`kid`）；验证：L0 编解码往返与 PII 字段缺席断言、L2 未绑定用户 1103 用例通过
  - v1 编解码、公开标识、Ed25519 原字节签名往返及 24 小时结构上限已验证。
  - 受限 PG17 通过签发服务验收，覆盖未绑定 1103、`p2p_disabled`、撤销会话 3414、时限、序列号和脱敏载荷。实际签发使用配置加载的开发 KMS，生产托管签名和凭据入口随运行态接入。
- [x] 10.2 实现 `verify`（`kid` 公钥、`[not_before−60s, not_after]`、同租户同宿主、持有私钥挑战）与验证公钥集合发布（轮换后旧 `kid` 保留 ≥ 24h）；验证：L0 跨宿主拒绝、篡改拒绝、冒用拒绝、轮换后旧证书通过四个用例
  - 2026-11-25 受限 PG17 + HTTP 验证自定义 issuer 和默认 issuer 的 JWKS。使用实际响应内的旧公钥验证轮换前证书，RSA 按租户隔离，设备证书旧公钥保留满 24 小时。
  - 内核验证已覆盖公钥标识、原载荷签名、时间边界、租户和宿主隔离以及设备持有证明。
  - 公钥轮换已持久化到平台签名密钥表，受限 PG17 验证轮换原子性、旧密钥保留和 OKP JWK 投影。
- [x] 10.3 实现 `status`（按 `device_key`、公钥哈希、用户绑定、用户 / 宿主 / 租户状态实时判定，只读副本 + 5s 缓存）与两个指标；验证：L2 设备吊销、宿主会话吊销后 5 秒内 `revoked` 用例通过
  - PG17 签发契约覆盖 Prometheus 的成功、拒绝及签名依赖失败计数，并核对签发期间无审计行。
  - PG17 只读连接验收 R4、R5、同一用户重绑与吊销命中计数。已验证缓存在撤销后第 4 秒仍可复用，到第 5 秒重查并拒绝。
  - 物理 PG17 副本回放追平时从副本读取。暂停回放后，缓存到期的 R4 查询回主库并返回 `revoked`。
- [x] 10.4 向 f5 交付证书 fixture（有效 / 过期 / 跨宿主 / 篡改四类）与 `mp-identity` 的公开接口文档；依赖：f5 任务 7.2（P2P 对等端注册的证书校验实现）；验证：f5 对 fixture 的校验测试在 CI 通过
  - 2026-11-26 F5 的 PG17 注册契约与公共验签接口均读取 `docs/contracts/fixtures/device-certificate-vectors.json` 的有效、过期、跨宿主、篡改样本。公开接口说明见 mp-auth 服务设计。已接入 `test-features (im)`，本地严格命令 7 项通过，远端 Rust workflow 当前为 `disabled_manually`，CI 验收继续跟踪。
  - 2026-12-02 独立 IM CI 的 `feature-contracts (im)` 通过。`should_verify_the_shared_device_certificate_vectors` 与 PG 对等端注册测试全部通过，证书测试目标共 3 项，无跳过。证书样本、公共验签器及 PG 合同的变更均纳入独立门禁触发范围。 [CI 作业](https://github.com/bingocatlion/miniApp/actions/runs/46892005246/job/143498321867) [公开验签接口](../../../docs/detailed-design/services/mp-auth.md#设备证书编码)

## 11. 清单令牌与清单（第 9 周，BE2）
- [x] 11.1 实现 `ManifestToken` 中间件（`mp:mt:{hash}` 60s 正缓存、3404 五种 reason、3403、`last_used_at` 每分钟一次、忽略 `ts&sign`）；验证：MF-08 通过，MF-09 按 3404 断言（见 design.md 冲突说明）
  - PG 鉴权阶段已通过生成路由的请求验证。覆盖 `mt` 唯一性、忽略 `ts&sign`、五种 3404 原因、暂停宿主 3403、租户及设备上下文和 `last_used_at` 的 60 秒跨连接写入限制。Redis 正缓存与失效继续跟踪。
  - 2026-12-04 本地双 API 验收共享正缓存、60 秒及原令牌截止约束、实时暂停与解封、旧令牌 3404。轮换提交后删除旧键，事务回滚不删。撤销链各原因的主动失效由 9.3 跟踪。 [验收记录](../../../docs/handoff/TASK-SNAPSHOT-2026-12-04-f3-manifest-binding-cache.md)
- [x] 11.2 实现发布快照 `SnapshotReader`（moka 10s → Redis 300s → PG 单次 JOIN、单飞、`invalidate`）；验证：L1 `should_return_only_own_tenant_rows_under_rls` 与击穿单飞用例通过
  - 真实 PG17 和 Redis 验证了租户隔离、两级缓存的读取顺序、共享键 TTL、错租户数据回退与双读取器失效。并发测试验证同键冷读只加载一次，以及本地失效等待已开始的填充。
- [x] 11.3 实现 `bucket()` 与 `select_slot()` 并生成 20 组 golden 向量文件供 f6 跨语言比对；验证：MF-01 – MF-06 通过，`cargo mutants -p mp-dist -- bucket` 存活率 ≤ 10%
  - Rust、Kotlin、Swift 和 TypeScript 的独立对照通过全部 20 组。10 万设备样本通过命中率、放量单调和跨应用相关性要求。受限 PG17 登录的候选槽位用例验证阈值下返回候选，阈值处返回 HTTP 404、3302 和 `not_in_bucket`。分桶与选槽的 8 个可编译变异均被检测到。
- [x] 11.4 实现清单状态判定顺序、dimina 过滤与回落、本地化名称、响应体与 `Cache-Control: no-store`；验证：MF-07、MF-10、MF-11 与 spec 别名回显用例通过
  - 正式 catalog 路由按租户解析 ID 或别名。真实 PG17 验证别名回显、跨租户 3000、平台下架和停用判定顺序。Redis 合同验证按已鉴权设备读版本、候选回落稳定版及版本过低理由。成功及业务错误均验证 `no-store`。启动检查写入继续由 12.2 跟踪。
- [x] 11.5 原生 `packageUrl` 在无 CDN 时采用存储单对象预签名 600 秒；Web `webBaseUrl` 由 f4 任务 3.5 提供 CDN 前缀签名（按 design.md 与 mp-dist.md §6）；验证：MF-17 源站到期契约通过，MF-12 由 f4 3.5 验证
  - 正式清单签发的下载链接从本地存储真实读回包内容。已有可推进时钟的存储契约验证满 600 秒拒绝。无 CDN 的 Web 请求返回 503 与 `no-store`。
- [x] 11.6 实现 `DistRateLimit` 清单三级限流（令牌 60 / IP 1200 / 宿主 20000 rpm）与 `Retry-After`；依赖：f2 任务 12.4；验证：L2 第 61 次请求 1005 用例通过
  - 正式清单先检查来源，再用已验证的令牌摘要和宿主身份计数。两个真实 API 进程通过 Redis 合在一起计数，第 61 次返回 HTTP 429、1005 与 `Retry-After`。受限 PG17 的路由契约覆盖多个令牌及来源共享宿主额度、来源跨宿主计数、可信代理和相邻路由的通用限流。
- [x] 11.7 实现 `dist.manifest_token.rotate`（Host 签名 + `X-Device-Sign` ±300s、新旧并存 7 天、>2 个吊销最旧）；验证：MF-16 与第三令牌吊销最旧用例通过
  - 证据（2026-11-28）：受限分发角色的真 API 进程完成 MF-16，拒绝旧时间戳、错误设备签名和换钥后的旧签名。迁移 0054 限定租户及宿主并将当前设备公钥锁保持到轮换提交。同秒轮换与精确 168 小时重叠由 PostgreSQL 仓储合同验证。

## 12. 启动检查与启动票据（第 9–10 周，BE2）
- [x] 12.1 实现 `LaunchTicketRepository` 与 `ttl_cleaner` 登记（`manifest_token`、`launch_ticket` 过期 1 天后删除）；依赖：f2 任务 11.5；验证：CT-32 通过
  - 2026-11-26 PG17 非超级用户完成启动票据签发、摘要存储和范围查询。错租户、错设备、无效格式及到期时均无有效票据。
  - 受限分发 worker 通过真实 PostgreSQL 租约按 1,000、1、0 连续处理。两类共 1,001 条到期记录被删除，未过保留期的记录完整保留，0050 双索引通过往返验证。
- [x] 12.2 实现 `dist.launch.check` 判定表与 `X-Dimina-Version` 记录（`mp:dimina:{device_key_id}` 30 天）、设备约束 3400；验证：MF-13、MF-14 及判定表每行一条 L2 用例通过
  - 2026-11-26 决策函数通过 14 个有名场景，包括实时租户暂停优先级、两种下架动作、宿主绑定及稳定版回落。设备绑定、版本记录及 HTTP 入口继续跟踪。
  - 受限分发角色通过 0051 读取认证租户和宿主下的活跃设备摘要。PG17 验证未设租户、错宿主、吊销设备及暂停宿主均读不到摘要。租户暂停可继续完成受限查询，以便返回暂停判定。
  - 2026-11-28 生产进程入口通过判定矩阵、跨租户设备 3400、租户暂停优先判定和 MF-15。配置 Redis 时记录部署前缀下的版本键并设置 30 天有效期，随后由正式清单路由读取该版本并回落到稳定版。
- [x] 12.3 `allowed=true` 时签发 `mplt_` 24h 并返回规范 `app_id`、`path`、`capabilities`、`scopes`、`allowed_domains`（按 Host Key 环境取 `oauth_client`）；验证：L2 别名启动归一与运行期配置用例通过
  - 2026-11-26 受限 PG17 分发角色读回规范 app ID、指定版本的包入口和按签名环境选择的域名白名单。旧包用页面列表首项，外部租户和外部版本读不到入口。正式 HTTP 装配继续跟踪。
  - 0052 在同一租户事务内锁定并复核租户、宿主和设备后签发。真实 PG17 双连接验证签发等待设备吊销提交，随后拒绝创建票据。2026-11-28 真实 API 进程验证别名归一、候选入口与稳定回退、按签名环境选择的白名单，以及票据与数据库期限一致。
- [x] 12.4 每设备 30 rpm 限流（依赖：f2 任务 12.4）与 `mp_launch_check_total{allowed,reason}` 指标；验证：L2 第 31 次 1005，`/metrics` 计数正确；MF-15（±300s 外 3401）通过
  - 2026-11-28 生产进程在本地和 Redis 后端均通过 30/31 边界、`Retry-After`、同宿主另一设备的独立额度。实抓 `/metrics` 对照五类业务结果。过期 Host 签名返回 3401。
- [x] 12.5 为 f6 / f7 导出 `launch.check` 与清单的契约 fixture（请求、响应、错误信封）到 `docs/contracts/fixtures/dist/`；验证：f7 任务 6.2 的 mock-dist 测试读取该 fixture 通过
  - 2026-11-28 导出 `launch.json` 与 `manifest.json`。SDK 签名 HTTP 集成测试用样本核对请求、成功回执、拒绝回执和清单 URL，测试令牌与时钟在运行时生成。

## 13. 开发种子工具（第 10 周，BE2）
- [x] 13.1 新增 `mp-server seed sample-app` 子命令骨架，加载数据库前检查 `RUN_MODE ∈ {development, staging}`；验证：集成测试 `RUN_MODE=production` 时非零退出且库内无新增行
  - 2026-11-28 实际二进制和隔离 PG17 验证生产配置、冲突的 CLI 环境参数、测试环境和缺失环境均被拒绝。Staging 配上本地 KMS 时在数据库写入前失败。
- [x] 13.2 幂等创建租户（含 `tenant_key`）、`user_source=host` 宿主 App、production Host Key（仅首次打印 secret）、种子开发者组织；验证：连续执行两次的测试断言行数不变、第二次无 secret 输出
  - 2026-11-28 隔离 PG17 同时运行两次，另复跑一次。只有首个回执带密钥，公开字段相同，每类记录只增加一条。解封库中签名材料并用首次回执的密钥复算，结果一致。
- [x] 13.3 从 `dimina/shared/jsapp/wx92269e3b2f304afc/wx92269e3b2f304afc.zip` 创建小程序（`app_alias` = 包 appid）、上传包对象、在稳定发布事务中将已校验版本从 `dev` 推进至 `online`、批准宿主绑定与 100% stable 发布行并失效快照；验证：种子后注册设备 → `launch.check` 返回 `mplt_` → 清单 `packageUrl` 可下载且 SHA-256 与包一致
  - 2026-12-02 在本机隔离 PostgreSQL 17.12 和签名存储上运行真实 CLI 及 API。官方 ZIP 版本 `1.0.66` 的设备注册、启动检查、清单和下载均返回 200。两次播种的发布回执一致，密钥仅首次输出。 [本机回执](../../../docs/gates/evidence/f3-local-sample-package-52a72d86/receipt.json)
- [ ] 13.4 在 `docs/` 开发者手册写明种子命令、输出字段与 demo 宿主配置方式；验证：f7 任务 11.1 按文档接入 staging 成功
  - 2026-12-04 已补齐开发手册并按本机 Docker 验收。四种平台的签名设备登记和启动检查均返回 200 及 `mplt_`，三个原生平台的清单、ZIP 下载与摘要一致。此轮 Web 夹具只播种原生 ZIP，Web 资产需配置 CDN。F7 的 Harmony NEXT 实际宿主验证仍待完成。 [接入手册](../../../docs/server/sample-app-host-guide.md) · [本机回执](../../../docs/gates/evidence/f3-local-sample-guide-20261204/receipt.json)

## 14. G3 闸口：身份底层件与分发访问控制契约测试（第 10 周，BE2）

- [ ] 14.1 汇总运行 CT-04、CT-07、CT-18、CT-31、CT-32、CT-33 与 MF-01 – MF-17（MF-18 除外）、SEQ-09 / SEQ-11 集成测试；验证：CI 任务 `g3-identity-dist` 全绿并归档报告
  - 2026-12-04 已接入同一个本地与 CI 闸口。本地闸口通过 164 项 Rust 用例，Rust、Kotlin、Swift、TypeScript 分别通过 20 组分桶向量。5 项端侧原生账号用例保持既有跳过。Rust 工作流仍处于手动禁用状态，远端作业回执待验。 [本地验收记录](../../../docs/handoff/TASK-SNAPSHOT-2026-12-04-f3-g3-identity-dist.md)
- [ ] 14.2 生成器覆盖率报告确认本 change 实现的方法（`auth.login/refresh/logout/mfa.enroll/mfa.verify/mfa.disable/password.change/user_info/menu` 9 个、`dist.device.register`、`dist.host_sessions.issue/revoke`、`dist.manifest.get`、`dist.manifest_token.rotate`、`dist.launch.check`、`oauth.device.challenge/session`、`oauth.session.me`）标为已实现，其余未挂载返回 404；依赖：f1 任务 4.8（覆盖率报告，G1）；验证：CI 覆盖率报告对应条目为 implemented
  - 2026-12-04 本机用 `mp-server routes --json` 和 `scripts/contract/coverage.mjs` 确认该条所列 18 个方法均为 `implemented`。GitHub 的 `dd` 工作流仍处于手动禁用，CI 产物待验。
- [x] 14.3 安全自查：令牌只存 hash、密钥不入日志、三面 token 交叉、签名重放与时间窗；验证：CT-27 与 aud 交叉用例通过并在 PR 附自查清单
  - 2026-12-04 本地 Docker 通过 CT-27、令牌摘要、会话撤销及签名重放合同。实际 API 验证三面本面访问与六种跨面 `401 / 1102`，签名时间窗和 JWT 密钥配置另行复验。共通过 65 项 Rust 测试，草稿 PR #3 已附自查清单与验收回执。 [复跑命令](../../../docs/handoff/TASK-SNAPSHOT-2026-12-04-f3-security-review.md) · [评审记录](https://github.com/bingocatlion/miniApp/pull/3)

## 15. F 退出联调支持（第 13–14 周，BE2）

- [ ] 15.1 在 staging 执行种子，配合 f7 四端 demo 宿主完成 `launch.check` 与清单拉取；依赖：f7 任务 13.1–13.3（F 退出联调）；验证：四端联调记录含 `mplt_` 与成功安装日志
- [x] 15.2 配合 f5 用两个宿主用户完成设备会话 → IM 凭据 → P2P 证书校验链路；依赖：f5 任务 8.3、8.5（G4 联调）；验证：f5 G4 用例日志中证书状态为 `valid`，吊销后 5 秒内 `revoked`
  - 2026-12-04 本机 Docker PostgreSQL 和 Redis 配合独立 Auth 与双 WSS 网关，通过设备会话为两名宿主用户换取 IM 凭据并校验随凭据返回的证书。两端初始状态为 `valid`。换钥和宿主会话吊销后均约 2 ms 读到 `revoked`，同宿主另一设备在首次撤销后仍为 `valid`，旧证书登记和邮箱写入被拒。 [本机验收](../../../docs/handoff/TASK-SNAPSHOT-2026-12-04-f3-g4-certificate-status.md)
- [x] 15.3 配合 f8 三控制台登录并收到动态菜单与按钮码（F 退出标准第 5 条）；依赖：f8 任务 11.1、11.7（G4 联调）；验证：三控制台 E2E 登录用例通过
  - 2026-12-04 本地 Docker 与真实 Chromium 复验三面 3/3。七个种子账号经实际认证读取动态菜单与按钮码，覆盖 MFA 和主动退出。 [F3 联调回执](../../../docs/handoff/TASK-SNAPSHOT-2026-12-04-f3-console-exit.md)
- [ ] 15.4 记录分发热路径性能基线：按 `testing/strategy.md` PF-01（清单 1,000 rps、90% 缓存命中）与 PF-02（冷缓存 300 rps）各跑一次，并压测 `launch.check`，结果写 `perf/baseline/dist.json`（F 只记录基线，阈值在 MVP4 验收）；验证：基线文件入库且含 p50 / p95 / p99、错误率与实例 CPU
  - 2026-12-04 完成一轮本地 Docker 30 分钟采样。PF-02 为 300.02 请求/秒、命中率 0%、零失败；PF-01 和 PF-09 实发为 964.26 和 485.34 请求/秒，混合阶段丢弃 90,727 次迭代，持续负载待复验。 [诊断记录](../../../docs/handoff/TASK-SNAPSHOT-2026-12-04-f3-dist-baseline.md#30-分钟采样诊断)
  - 2026-12-04 增加分时请求计数、传输错误码及资源采样。回环探针通过。六分钟短测冷阶段通过，暖阶段出现容器 `oom` 事件且 k6 退出 `-9`。资源采样支持逐条落盘。 [分段复跑](../../../docs/handoff/TASK-SNAPSHOT-2026-12-04-f3-dist-baseline.md#分段复跑)
  - 2026-12-04 两轮 4 GiB 隔离对照短测均无 OOM 和传输失败。默认清单预分配下丢弃 187 次，800 ms 清单预分配下丢弃 1,531 次。新增虚拟用户配置回执，正式混合负载待复验。 [内存与并发对照](../../../docs/handoff/TASK-SNAPSHOT-2026-12-04-f3-dist-baseline.md#内存隔离与清单并发)
  - 2026-12-04 默认清单预分配加 `GOMAXPROCS=4` 的三分钟短测通过前置核对。清单和启动检查实发 1,000.01 和 500.00 请求/秒，命中下界 89.9996%，零丢弃、零传输失败、零 OOM。正式长测复用该配置。 [短测数据](../../../docs/handoff/TASK-SNAPSHOT-2026-12-04-f3-dist-baseline.md#内存隔离与清单并发)
  - 2026-12-04 正式复跑 PF-02 冷阶段 300.02 请求/秒、零失败。暖阶段约 12 分 33 秒后触发容器 OOM，k6 终止。容器可写层对照已启动，继续采样 cgroup 内存构成。 [正式复跑诊断](../../../docs/handoff/TASK-SNAPSHOT-2026-12-04-f3-dist-baseline.md#正式复跑的内存诊断)
  - 2026-12-04 磁盘版暖阶段仍触发 OOM，采样定位为匿名内存增长，同时记录到 k6 和 API 进程 RSS 增长。已启动含逐进程资源采样的 600 秒对照。 [磁盘版退出回执](../../../docs/gates/evidence/f3-dist-20261204-disk-backed-oom/receipt.json)
  - 2026-12-04 600 秒分配器对照无 OOM，冷阶段 300.02 请求/秒且零丢弃。暖阶段实发清单 989.93、启动检查 495.23 请求/秒，丢弃 8,908 次迭代。30 分钟达标采样继续验收。 [对照回执](../../../docs/gates/evidence/f3-dist-20261204-arena-pilot/receipt.json)
  - 2026-12-04 独立数据卷对照缩小吞吐缺口，暖阶段实发清单 995.41、启动检查 499.14 请求/秒，丢弃 3,272 次迭代。已启动带独立 120 秒预热回执的完整 30 分钟采样。 [数据卷回执](../../../docs/gates/evidence/f3-dist-20261204-volume-pilot/receipt.json)
  - 2026-12-04 加入独立冷测和混合暖测入口。复跑使用全新夹具，回执记录已完成阶段和完整预定时长。当前轮冷测低于配置速率，继续按独立 PF-02 验收。 [单阶段说明](../../../docs/bugfix/BugFix-20261204-dist-diagnostic-windows.md#单阶段复跑)
  - 2026-12-04 在独立数据卷与 4 GiB 限额下完成 30 分钟暖测，零 OOM。清单和启动检查实发 996.71 与 498.76 请求/秒，丢弃 8,162 次，传输失败 144 次。同镜像独立冷测实发 297.17 请求/秒，丢弃 171 次且零传输失败。持续负载门槛仍待复验。 [双运行回执](../../../docs/gates/evidence/f3-dist-20261204-volume-formal/receipt.json)
  - 2026-12-04 诊断样本加入 PostgreSQL WAL 写入与同步计数及累计耗时。压测容器使用一次性数据库启用 WAL 计时，按分时窗口定位写入等待。 [WAL 诊断](../../../docs/bugfix/BugFix-20261204-dist-diagnostic-windows.md#wal-写入诊断)
  - 2026-12-04 `perf/baseline/dist.json` 已入库，纳入正式暖测、同镜像 300.02 请求/秒的冷测及 297.17 请求/秒的独立复测。每项保留实际分位数、错误率、实例 CPU 和原始回执位置。持续混合负载仍待验收。 [F 阶段数据](../../../perf/baseline/dist.json)
  - 2026-12-04 WAL 计时短测零 OOM。暖测最后一分钟 11,753 次传输失败与同步耗时升高重叠，最后两个采样区间平均同步耗时约 9.66 ms 和 10.22 ms。保留具名 SQL 统计及原始阶段指纹。 [WAL 短测回执](../../../docs/gates/evidence/f3-dist-20261204-wal-timing-pilot/receipt.json)
  - 2026-12-04 启动票据的授权确认和插入使用同一租户事务。PostgreSQL 17 合同验证签发事务深度 `[1]`、并发吊销拦截、失败回滚和原票据行为，三组 20 项测试通过。新版本吞吐待复验。 [启动事务回归](../../../docs/bugfix/BugFix-20261204-launch-ticket-transaction.md)
  - 2026-12-04 新版 ARM64 Release 镜像完成 180 秒混合短测。正式阶段实发清单 984.14、启动检查 492.35 请求/秒，丢弃 4,233 次且零传输错误。预热中 WAL 同步延迟升高后出现内存上限事件，安排同镜像提高容器内存限额的单变量对照。 [短测回执](../../../docs/gates/evidence/f3-dist-20261204-launch-ticket-tx-pilot/receipt.json)
  - 2026-12-04 同镜像 5 GiB 对照的正式 180 秒实发清单 999.37、启动检查 499.72 请求/秒，丢弃 166 次，零请求失败和零 OOM。两阶段内存峰值均低于 4 GiB。下一轮使用同配置执行完整 30 分钟混合负载。 [对照回执](../../../docs/gates/evidence/f3-dist-20261204-launch-ticket-tx-5g/receipt.json)
  - 2026-12-05 同镜像 5 GiB 长测预热达到配置速率，零丢弃。正式阶段最后一个资源样本在 283.27 秒，随后回执记录 OOM 和 k6 `-9`，没有正式吞吐汇总。三个 API 在第 140.32 秒各达到 522 个线程，随后匿名内存继续增长。持续混合负载仍待验收。 [中断回执](../../../docs/gates/evidence/f3-dist-20261205-launch-ticket-5g-oom/receipt.json)
  - 2026-12-05 新增每 HTTP worker 的可选阻塞线程上限。配置合同 19 项通过，实际 CLI 复验正值和零值。随后保留 5 GiB 限额和混合负载，测量线程上限对内存增长与吞吐的影响。 [配置回归](../../../docs/bugfix/BugFix-20261205-http-worker-blocking-limit.md)
  - 2026-12-05 每 HTTP worker 限 8 个阻塞线程的对照预热达标。正式 600 秒计划运行因 OOM 中断，最后采样为第 574.05 秒，三个 API 的线程峰值为 115、114、114。正式吞吐汇总缺失，持续负载验收仍开放。 [中断回执](../../../docs/gates/evidence/f3-dist-20261205-http-blocking-cap8-oom/receipt.json)
  - 2026-12-05 增加一次性 PostgreSQL 的 WAL 同步方式对照及实际配置回执。以原服务镜像启动独立 30 分钟混合负载，SQL 确认 `wal_sync_method=fsync`、持久化开关开启。 [复验记录](../../../docs/handoff/TASK-SNAPSHOT-2026-12-04-launch-ticket-transaction.md#wal-同步方式对照)
  - 2026-12-05 `fsync` 首轮受宿主反复休眠干扰，正式计时负载未开始，归档为无效窗口。复跑期间启用 macOS 防空闲休眠。 [中断回执](../../../docs/gates/evidence/f3-dist-20261205-fsync-host-sleep/receipt.json)
  - 2026-12-05 运行器拒绝超出计划窗口和 k6 收尾余量的计时结果，并保留原始阶段文件。回归覆盖异常时长及正常收尾。 [计时回归](../../../docs/bugfix/BugFix-20261205-dist-wal-method.md#宿主休眠造成的计时偏差)
  - 2026-12-05 防休眠 `fsync` 复跑正式阶段采集 142 个样本，最后采样第 1,428.73 秒后因 OOM 退出。预热计时正常，运行期间未观察到系统睡眠，API 线程峰值各 114。正式吞吐汇总缺失。 [复跑回执](../../../docs/gates/evidence/f3-dist-20261205-fsync-awake-oom/receipt.json)
  - 2026-12-05 保留 API 与数据服务的 5 GiB 限额，将 k6 改由共享回环网络的 2 GiB 容器运行。5% 速率试跑三阶段全程零失败、零丢弃，已启动原定速率的 60 秒冷测和 1,800 秒混合负载。 [对照试跑回执](../../../docs/gates/evidence/f3-dist-20261205-k6-sidecar-pilot/receipt.json)
  - 2026-12-05 分离容器满载复验的冷测和预热均达到速率且零失败、零丢弃。正式混合阶段第 771.66 秒已观察到服务容器两次 OOM kill，两台 API 因此退出，随后主动停止试验。k6 容器无 OOM。正式吞吐汇总仍待取得。 [中断回执](../../../docs/gates/evidence/f3-dist-20261205-k6-sidecar-service-oom/receipt.json)
  - 2026-12-05 运行器在轮询和收尾时检查三台 API 的进程状态，任一退出便终止当前窗口并保留诊断。真实 Docker 故障注入已验证此行为。 [回归记录](../../../docs/bugfix/BugFix-20261205-dist-api-process-exit.md)
  - 2026-12-05 资源采样同时记录 PostgreSQL 检查点计数与写盘耗时，阶段回执记录实际检查点设置。隔离 PG17 手动检查点和本机分发冷测通过，仍需满载复验。 [诊断记录](../../../docs/bugfix/BugFix-20261205-dist-checkpoint-samples.md)
  - 2026-12-05 带检查点采样的满载复验在正式阶段第 606.73 秒记录一次 API OOM kill，运行器自动中止。临近 OOM 的采样间隔内 WAL 同步均值为 24.33 ms，定时与请求检查点计数分别维持 2、0。k6 容器无 OOM，正式吞吐汇总缺失。 [中断回执](../../../docs/gates/evidence/f3-dist-20261205-checkpoint-formal-oom/receipt.json)
  - 2026-12-10 启动票据的授权锁定与插入合并为同一 PostgreSQL 语句。实库合同验证一条签发 SQL、租户事务深度 1、并发撤销、暂停和失败回滚。60 秒混合短测实发清单 999.03 次/秒、启动检查 500.02 次/秒，零失败、丢弃 59 次。持续混合负载继续验收。 [阶段快照](../../../docs/handoff/TASK-SNAPSHOT-2026-12-10-f3-launch-ticket-statement.md)
