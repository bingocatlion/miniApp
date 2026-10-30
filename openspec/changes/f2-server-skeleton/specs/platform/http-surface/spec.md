# Spec Delta

## Purpose

规定 `mp-server` 对外七个 API 面的路径、中间件执行顺序、响应信封、错误码、分页、并发修订、语言协商、版本兼容、安全头与健康端点的统一行为，所有业务模块在此之上挂载接口。

## ADDED Requirements

### Requirement: 七个面的路径前缀与身份
服务端 MUST 按下表区分面并只在对应前缀下挂载该面接口：公开 `/api/v1/public`（匿名）、开发者 `/api/v1/dev`（aud `mp-dev`）、租户 `/api/v1/tenant`（aud `mp-tenant`）、运营 `/api/v1/admin`（aud `mp-ops`）、分发 `/v1/dist`、授权中心 `/oauth2` 与 `/.well-known`、开放 API `/v1/open`；健康 `/api/v1/health/{live,ready}`、`/metrics`、`/api/v1/version` 不属于任何业务面。路径 SHALL NOT 含租户 id。

#### Scenario: 未知路径
- **WHEN** 请求 `GET /api/v2/dev/orgs`
- **THEN** 响应 HTTP 404，信封 `code=1002`，响应头含 `X-Request-Id`

#### Scenario: 面内未实现方法
- **WHEN** 请求 catalog 中存在但未挂载实现的 `POST /api/v1/tenant/host-apps`
- **THEN** 响应 HTTP 404，信封 `code=1002`

### Requirement: 控制台面中间件执行顺序
三个控制台面 MUST 按执行顺序（外 → 内）经过：Cors → TracingLogger → HttpObservability → RequestId → IP 限流 → I18n → Auth（按前缀校验 aud）→ TenantIsolation → 租户限流 → Idempotency → Casbin。任一环节拒绝 SHALL 立即返回，内层环节不执行。

#### Scenario: 未认证请求不进入 Casbin
- **WHEN** 无 `Authorization` 头请求 `GET /api/v1/dev/orgs`
- **THEN** 响应 HTTP 401 `code=1102`，Casbin 判定计数指标不增加

#### Scenario: 已认证但无权限
- **WHEN** 有效 `mp-tenant` token 的 `tenant_auditor` 请求已挂载的 `tenant.settings.update`
- **THEN** 响应 HTTP 403 `code=1103`，且该请求未写入幂等记录

#### Scenario: aud 与前缀不符
- **WHEN** 用 aud 为 `mp-dev` 的 token 请求 `/api/v1/admin/...`
- **THEN** 响应 HTTP 401 `code=1102`

### Requirement: 非控制台面中间件顺序
公开面 MUST 只经过 Cors → TracingLogger → HttpObservability → RequestId → IP 限流 → I18n，不做认证；分发面 SHALL 经过 TracingLogger → HttpObservability → RequestId → 分发限流 → 宿主签名或清单令牌 → TenantIsolation → I18n，且不启用 CORS；授权中心面 SHALL 先 IP 与客户端限流再按路由做客户端认证、设备会话或宿主签名之一；开放 API 面 SHALL 经过 IP 限流 → OAuthBearer → 租户限流 → Scope。健康端点不经过任何中间件。

#### Scenario: 分发面缺签名
- **WHEN** 无 `X-Host-Key` / `X-Host-Sign` 请求 `POST /v1/dist/launch:check`
- **THEN** 响应 HTTP 401 `code=3401`

#### Scenario: 开放 API 缺 scope
- **WHEN** 有效 user token 不含 `file.write` 而调用已挂载的 `open.files.presign`
- **THEN** 响应 HTTP 403 `code=3419`

#### Scenario: 健康端点无需凭据
- **WHEN** 无任何头请求 `GET /api/v1/health/live`
- **THEN** 响应 HTTP 200

### Requirement: 统一响应信封
成功响应 MUST 为 `{"code":0,"message":…,"data":…}`，分页时另带 `pagination`；错误响应 MUST 为 `{"code","error_key","message","details"?,"request_id"}`；每个响应 SHALL 带响应头 `X-Request-Id`。`message` 按协商语言本地化；`code=1000` 的内部原因只进日志，不出现在响应体。

#### Scenario: 错误响应字段
- **WHEN** 请求参数校验失败
- **THEN** 响应 HTTP 400，body 含 `code=1001`、`error_key="error.params.invalid"`、`details.fields[]`、与响应头相同的 `request_id`

#### Scenario: 内部错误不泄露原因
- **WHEN** handler 内部发生未分类错误
- **THEN** 响应 HTTP 500 `code=1000`，body 不含堆栈或 SQL 文本，日志中记录内部原因与同一 `request_id`

### Requirement: 错误码词典封闭
公开接口返回的 `code` MUST 属于 `_conventions/error-codes.md` 词典，HTTP 状态、`error_key`、可重试标记 SHALL 与词典一致；9000–9199 保留段 MUST NOT 由服务端返回。每个 `error_key` MUST 在 `locales/{zh-CN,en-US,ja-JP}.toml` 三份都存在，缺任一 key 时服务启动失败。

#### Scenario: 词典一致性
- **WHEN** 运行错误码一致性测试
- **THEN** 服务端错误码枚举与 `docs/contracts/error-codes.json` 的码、HTTP 状态、`error_key`、可重试标记逐项相等，且枚举中无 9000–9199 的码

#### Scenario: 缺少日文词条
- **WHEN** `locales/ja-JP.toml` 缺少 `error.release.gate`
- **THEN** 服务启动以非零码退出并输出缺失的 key

### Requirement: 授权中心错误体兼容 RFC 6749
`/oauth2/*` 的错误响应 MUST 在信封字段之外同时包含 `error` 与 `error_description`，映射为：3410 / 3418 → `invalid_client`，3411 / 3402 → `invalid_grant`，3412 → `invalid_scope`，3413 → `consent_required`，3417 → `invalid_request`，1005 → `slow_down`。

#### Scenario: 授权码失效
- **WHEN** `/oauth2/token` 返回 `code=3411`
- **THEN** 响应 HTTP 400，body 同时含 `"error":"invalid_grant"`、`error_description`、`"code":3411`、`request_id`

### Requirement: 控制台分页参数
控制台列表接口 MUST 接受 `page`（≥ 1，默认 1）、`page_size`（1–200，默认 20）与 `sort=field:asc|desc`（字段须在该接口白名单内），响应 `pagination{page,page_size,total,total_pages}`；总数超过 100,000 时 `total` 可为估算值并带 `pagination.estimated=true`。默认排序 SHALL 为 `created_at DESC, id DESC`。越界或非白名单排序 MUST 返回 1001。

#### Scenario: page_size 越界
- **WHEN** 请求 `?page_size=500`
- **THEN** 响应 HTTP 400 `code=1001`，`details.fields[]` 含 `page_size`

#### Scenario: 非白名单排序字段
- **WHEN** 请求 `?sort=password_hash:asc`
- **THEN** 响应 HTTP 400 `code=1001`

### Requirement: 游标分页
分发与开放 API 列表 MUST 使用不透明 base64url `cursor` 与 `limit`（1–100，默认 20），响应 `data.items[]` 与 `data.next_cursor`（`null` 表示结束）；游标编码 `(sort_key, id)` 且 24 小时后失效，过期或被篡改的游标 SHALL 返回 HTTP 400 `code=1004`。

#### Scenario: 游标过期
- **WHEN** 使用 25 小时前签发的 `cursor`
- **THEN** 响应 HTTP 400 `code=1004`

#### Scenario: 末页
- **WHEN** 最后一页返回
- **THEN** `data.next_cursor` 为 `null`

### Requirement: 修订号乐观并发
可更新资源 MUST 携带 `revision`；带 `expected_revision` 的更新在不匹配时 SHALL 返回 HTTP 409 `code=3901`，`details.current_revision` 为当前值，且不产生任何写入。

#### Scenario: 修订冲突
- **WHEN** 资源当前 `revision=8`，请求带 `expected_revision=7`
- **THEN** 响应 HTTP 409 `code=3901`，`details.current_revision=8`，资源未改变

### Requirement: 语言协商
响应语言 MUST 依次取：`?lang=`、用户偏好 `users.locale`、`Accept-Language`、租户默认语言、平台默认 `zh-CN`，且只在 `platform_settings.locales` 支持列表内选取；响应 SHALL 带 `Content-Language`。

#### Scenario: query 优先
- **WHEN** 请求带 `?lang=ja-JP` 与 `Accept-Language: en-US`
- **THEN** `message` 为日文，响应头 `Content-Language: ja-JP`

#### Scenario: 不支持的语言回落
- **WHEN** 匿名请求只带 `Accept-Language: fr-FR`
- **THEN** 响应语言为 `zh-CN`

### Requirement: SDK 版本门与契约版本
请求头 `X-SDK-Version` 低于当前 `min_sdk_version` 时，服务端 MUST 返回 HTTP 426 `code=1006` 并在 `details` 中给出最低版本；`GET /api/v1/version` SHALL 返回 `{build, contract_release_id, min_sdk_version}`，其中 `contract_release_id` 与构建时嵌入的 `catalog.json` 一致。

#### Scenario: SDK 过旧
- **WHEN** `min_sdk_version=0.3.0`，请求带 `X-SDK-Version: 0.2.9`
- **THEN** 响应 HTTP 426 `code=1006`，`details.min_sdk_version="0.3.0"`

#### Scenario: 版本接口
- **WHEN** 请求 `GET /api/v1/version`
- **THEN** 响应含 `contract_release_id`，其值等于构建所用 `docs/contracts/catalog.json` 中的值

### Requirement: 编译关闭的可选能力返回专用码
已实现但因 cargo feature 或配置关闭的可选能力接口 MUST 保持挂载并返回专用码：搜索 3500 `SearchDisabled`、分析 3600 `AnalyticsDisabled`、IM 3800 `ImDisabled`（HTTP 404），而不是路由缺失。

#### Scenario: 未启用 im 的构建
- **WHEN** 不含 `im` feature 的构建收到已在 catalog 中且其实现受 `im` 门控的 `POST /v1/open/im/messages:send`
- **THEN** 响应 HTTP 404 `code=3800`

#### Scenario: 搜索引擎为 none
- **WHEN** `SEARCH_ENGINE=none` 时调用已挂载的 `dev.search`
- **THEN** 响应 HTTP 404 `code=3500`

### Requirement: 缓存与跨域头
所有响应 MUST 带 `Cache-Control: no-store`，`/.well-known/*` 除外（`max-age=300`）；CORS SHALL 只对控制台三面与公开面按 `CORS_ALLOWED_ORIGINS` 白名单放行；分发面与开放 API 不返回 CORS 头，但 `/v1/dist/search` 与清单接口 MUST 接受 `Origin: null`。

#### Scenario: 非白名单来源
- **WHEN** `Origin: https://evil.example` 预检 `/api/v1/dev/orgs`
- **THEN** 响应不含 `Access-Control-Allow-Origin`

#### Scenario: JWKS 可缓存
- **WHEN** 请求 `GET /.well-known/jwks.json`
- **THEN** 响应头 `Cache-Control: max-age=300`

### Requirement: 健康与就绪
`GET /api/v1/health/live` MUST 在进程存活时始终 200；`GET /api/v1/health/ready` SHALL 在 db、migrations、audit、storage 全部通过时 200，否则 503 并返回 `checks{db,migrations,audit,storage,redis,search,analytics,im}`；redis、search、analytics 不可用只标 `degraded`，不使就绪失败。

#### Scenario: Redis 不可用
- **WHEN** Redis 宕机而 DB、迁移、审计、存储正常
- **THEN** `/ready` 返回 200，`checks.redis="degraded"`

#### Scenario: 数据库不可用
- **WHEN** 数据库连接失败
- **THEN** `/ready` 返回 503，`checks.db` 为失败

### Requirement: 请求日志字段与脱敏
每个请求 MUST 输出一行结构化 JSON 日志，含 `ts`、`level`、`service`、`role`、`trace_id`、`request_id`、`surface`、`tenant_hash`、`principal_kind`、`op`（方法 ID）、`outcome`、`code`、`latency_ms`；D 类字段（口令、token、`sign`、`authorization`、`code_verifier` 等）SHALL 输出为 `[REDACTED]`，所有环境使用同一脱敏层。

#### Scenario: 登录口令不入日志
- **WHEN** 请求 `auth.login` 携带 `password` 与 `MP_SENTINEL_` 哨兵值
- **THEN** 日志 sink 中哨兵值出现 0 次，`password` 字段值为 `[REDACTED]`

#### Scenario: 日志含方法 ID
- **WHEN** 已挂载的 `dev.orgs.list` 请求完成
- **THEN** 该请求日志行 `op="dev.orgs.list"`、`surface="dev"`
