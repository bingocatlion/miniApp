# ID、时间、配置与 feature 约定

## 1. ID

| 对象 | 内部主键 | 对外 ref | 规则 |
|---|---|---|---|
| 所有新表 | `uuid` `DEFAULT mp_platform.uuid_v7()` [搬: `0000_platform`] | 前缀 + base32（Crockford）编码 uuid | 前缀：`mp_tnt_` 租户、`mp_org_` 组织、`mp_app_` 小程序、`mp_ver_` 版本、`mp_rel_` 发布、`mp_rev_` 审核、`mp_usr_` 终端用户、`mp_host_` 宿主 App、`mp_file_` 文件 |
| `appId`（dimina 可见） | 同 `miniapp.id` | `mp_app_<base32>`（约 30 字符）；也接受租户自定义别名 `app_alias`（`^[a-z][a-z0-9_]{3,31}$`，租户内唯一） | 清单与 dimina 用 `appId`；`project.config.json.appid` 必须等于其一 |
| `openid` | — | `o_` + 26 字符 base32（HMAC(tenant_key, "oid\0" ‖ user_id ‖ app_id) 截断；`"oid\0"` 为域分隔前缀） | 对 (tenant, app, user) 稳定，不可逆 |
| `unionid` | — | `u_` + 26 字符 | 对 (tenant, org, user) 稳定 |
| 沿用表（users、tenants、files、casbin_rule、menus） | `users.id bigint`、`tenants.id uuid` [搬] | 不暴露 bigint，对外 `mp_usr_` 由 uuid 映射列承载 | `users` 加 `public_id uuid UNIQUE DEFAULT uuid_v7()` |
| `version_code` | `bigint` 全局序列 `mp_release.version_code_seq` | 原样 | 单调递增，dimina 比较用 |
| `request_id` | UUID v7 | 原样 | 客户端生成 |
| 不透明 token | 32 字节 CSPRNG base64url，库内只存 SHA-256 | 前缀：`mpat_` 用户 / 客户端 access、`mprt_` refresh、`mpdv_` SDK 设备会话、`mpac_` 授权码、`mpcr_` 控制台 refresh、`hk_` Host Key、`mpmt_` 清单令牌（base64url，不含需百分号编码的字符，Android 不解码 query）、`mplt_` 启动票据、`mps_` AppSecret、`mphu_` 宿主用户 token、`whsec_` webhook 密钥、`mp_ses_` IM 会话 ref | 前缀用于日志脱敏与泄露扫描（gitleaks 规则） |
| 设备 id | 宿主生成稳定 id → 服务端只存 `device_hash = HMAC(tenant_key, "dev\0" ‖ device_id)` | — | 不存原值；`unionid` 用前缀 `"uid\0"`；IM 设备号 `im_device_id` 用前缀 `"imdev\0"`（ADR-0001） |
| 设备密钥引用 | `device_key.id` | `mp_dk_` + 26 位大写 Crockford Base32 | 注册和设备密钥轮换返回同一引用 |
| 规范 V2 私聊引用 | `ab_im.im_conversations.push_ref` | `conv_` + 26 位大写 Crockford Base32 | 私聊外推通过 `session_ref` 下发，读取受租户和宿主约束 |

`mp_kernel::ids::OpaqueToken` 负责控制台刷新、设备会话、清单、启动票据和宿主用户令牌。`generate` 使用系统随机源，`hash` 返回含前缀的完整字符串的 32 字节 SHA-256。签发方用 `hash` 生成持久化键，在授权响应边界用 `expose` 借用明文。验证方用 `presented_hash` 检查令牌族与规范编码并取得摘要。`Debug` 输出固定脱敏标记。 [Rust 示例](../../../crates/mp-kernel/src/ids.rs)

`mp_kernel::identity_derivation` 使用设备 ID 的 UTF-8 字节与 UUID 的 16 字节网络序表示。`openid` 和 `unionid` 的 MAC 使用 RFC 4648 大写 Base32，取前 26 个字符后加 `o_` 或 `u_`。固定测试向量见 [Rust 实现](../../../crates/mp-kernel/src/identity_derivation.rs)。

`mp_kernel::ids::PublicIdKind` 为终端用户、宿主和设备密钥生成前缀加 26 位大写 Crockford Base32 的引用。解码要求前缀、长度与字符集匹配，并拒绝超出 128 位的值。对外 JSON 中的 `user_ref` 使用此格式，解码结果还须进入原有租户授权检查。 [Rust 示例](../../../crates/mp-kernel/src/ids.rs)

## 2. 时间

- 存储 `timestamptz`，API RFC 3339 UTC，毫秒精度。
- 所有表 `created_at`、`updated_at`（触发器维护）；只追加表无 `updated_at`。
- TTL 字段 `expires_at`，由 worker 清理；清理有界（每批 1000）。
- 身份与分发使用 `mp_kernel::clock::Clock` 取得当前 UTC 时间。服务把截止时间或比较时刻绑定到 SQL，测试推进同一时钟覆盖到期边界。

## 3. 配置分层

[搬: `crates/backend/src/config/mod.rs` `AppConfig::load()`]：`config/default.toml` → `config/{RUN_MODE}.toml` → `config/local.toml` → 环境变量前缀 `APP__`（分隔 `__`）。

| 变量 | 默认 | 说明 |
|---|---|---|
| `MP_ROLE` | `all` | `all \| api \| worker \| im \| auth`；决定监听与 worker 启动 |
| `SERVER_HOST` / `SERVER_PORT` | `0.0.0.0` / `8080` | [搬] |
| `PROTOCOL_SERVER_PORT` | `8081` | feature `im` |
| `DATABASE_URL`、`DATABASE_BACKEND` | — / `diesel` | [搬] |
| `REDIS_URL` | — | `CACHE_BACKEND=redis` 时必填，作为默认种子地址 |
| `CACHE_BACKEND` | `none` | `none \| redis`，Redis 需要 feature `redis-cache` |
| `REDIS_MODE` | `standalone` | `standalone \| sentinel \| cluster` |
| `STORAGE_BACKEND` | `local` | `local \| proxy_s3 \| direct_s3` [搬: `config/{local_storage,proxy_s3,direct_s3}.toml`] |
| `MQ_BACKEND` | `basu` | `basu \| nats` |
| `SEARCH_ENGINE` | `none` | `none \| typesense \| meilisearch`，其余见 `SearchConfig` |
| `SEARCH_URL` / `SEARCH_API_KEY` | 所选引擎的配置文件值 | 可覆盖所选引擎的 HTTP(S) 基础地址与密钥 |
| `ANALYTICS_BACKEND` | `none` | `none \| duckdb \| clickhouse` [搬: `AnalyticsBackend::from_str`] |
| `AUDIT_BACKEND` | `db` | `db \| file \| quickwit` |
| `JWT_SECRET` / `JWT_*` | 必填 | [搬: `JwtConfig`]；按 aud 分密钥 `JWT_SECRET_DEV/TENANT/OPS`；IM 协议 token 用 `JWT_SECRET_IM`（aud `mp-im`，ADR-0001） |
| `CONSOLE_THROTTLE_KEY` | 启用控制台认证时必填 | 至少 32 字节的独立材料，同一环境的控制台实例共享，用于登录限流主体 HMAC |
| `CONSOLE_CAPTCHA_VERIFY_URL` / `CONSOLE_CAPTCHA_VERIFY_BEARER` | 启用控制台认证时必填 | HTTPS 验证端点与服务凭据，development 可使用回环 HTTP |
| `KMS_BACKEND` / `KMS_LOCAL_KEY_FILE` | — | 本地文件提供者选择 `local`，限 `RUN_MODE=development`；密钥文件包含 32 个二进制字节 |
| `KMS_CONSOLE_MFA_WRAP_REF` | 启用控制台认证时必填 | 控制台 TOTP 密钥所用的 KMS 信封引用 |
| `KMS_PUSH_CREDENTIAL_WRAP_REF` | 启用宿主推送凭据管理时配置 | APNs、FCM、Harmony 凭据的 KMS 信封引用 |
| `IM_CREDENTIAL_TTL_SECS` | `900` | IM 协议 token 有效期（ADR-0001） |
| `DEVICE_CERT_SIGNING_KEY_REF` | 必填（feature `im`） | 设备证书 Ed25519 签名密钥的 KMS 引用（ADR-0003） |
| `OAUTH_SIGNING_KEY_REF` | 必填 | KMS 引用，JWKS 轮换见 `services/mp-auth.md` |
| `HOST_SIGN_WINDOW_SECS` | `300` | 分发签名时间窗 |
| `HOST_SIG_REPLAY_TTL_SECS` | `600` | 验签通过后保留重放标记的秒数 |
| `DIST_MANIFEST_RPM_PER_TOKEN`、`DIST_MANIFEST_RPM_PER_IP`、`DIST_MANIFEST_RPM_PER_HOST` | `60`、`1200`、`20000` | 清单的令牌、来源 IP、宿主每分钟额度 |
| `TRUSTED_PROXIES` | 空 | 清单来源计算允许的代理 IP 列表，逗号分隔 |
| `MANIFEST_CDN_BASE`、`CDN_SIGN_KEY_REF`、`CDN_SIGN_KEY_ENVELOPE_FILE` | — | CDN 端点、KMS 密钥引用与二进制密文文件 |
| `PACKAGE_BUCKET` | `mp-packages` | 清单源站预签名使用的私有包桶 |
| `CRON_AUTH_TOKEN` | — | [搬] worker 内部身份 |
| `HTTP_RATE_LIMIT_WINDOW_SECS` / `_MAX_REQUESTS` | `60` / `120` | [搬] |
| `MP_INSTANCE_COUNT` | `1` | Redis 限流降级时全局额度拆分到各实例 |
| `MIN_SDK_VERSION` | `0.1.0` | 兼容门 |

六类选择器集中在 `AppConfig.adapters` 下。`SEARCH_ENGINE` 对应 `adapters.search.backend`，其余使用 `STORAGE_BACKEND`、`CACHE_BACKEND`、`MQ_BACKEND`、`ANALYTICS_BACKEND` 和 `AUDIT_BACKEND`。先合并默认、环境与本地配置文件，再应用扁平环境变量和 `APP__ADAPTERS__<GROUP>__BACKEND` 等覆盖。

旧的 `filesystem.storage_mode`、`search.engine`、`analytics.backend` 和 `audit.backend` 仍可按同一优先级配置。同一层同时提供新旧路径时使用新路径。审计启用状态由原有 `audit.enabled` 控制。

启动时先校验选择器和 Cargo feature，再初始化依赖。`proxy_s3` 与 `direct_s3` 需要 `s3-storage`，`redis` 需要 `redis-cache`，`nats` 需要 `mq-nats`，数据库审计需要 `diesel-backend`。不存在的选择给出允许值，缺少编译支持时给出配置键与 feature 名。

## 4. cargo feature

| crate | feature | 默认 | 内容 |
|---|---|---|---|
| `mp-server` | `diesel-backend`、`protocol-storage-postgres` | 开 | [搬] |
| | `scylla-backend`、`redis-cache`、`s3-storage`、`mq-nats`、`otel` | 关 / 关 / 开 / 关 / 关 | [搬] |
| | `search-typesense`、`search-meilisearch`、`search-embedding-openai` | 关 | [搬] |
| | `analytics-duckdb`、`analytics-clickhouse` | 关 | 恢复 |
| | `im` | 关 | `mp-im` 整体 |
| `mp-sdk-core` | `file`、`media`、`store`、`updates`、`request` | 开 | 核心 |
| | `management`（= `management-dev` + `management-tenant` + `management-ops`） | 关（控制台 wasm 按应用只开对应子 feature） | W 节；三个子 feature 互不依赖，用于开发者 / 租户 / 运营三个包互相排除 |
| | `im`、`im-group`、`p2p`、`p2p-iroh`、`animation`、`e2ee`、`ffmpeg-linked` | 关 | 可选 |
| | `client-storage-redb`、`client-storage-sqlite`、`client-storage-indexeddb` | 平台决定 | [搬] |

CI 矩阵：默认、`--all-features --no-default-features` 组合见 `ops/cicd-and-migrations.md`。
