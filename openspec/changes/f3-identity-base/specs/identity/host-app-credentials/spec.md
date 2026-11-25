# Spec Delta

## Purpose

定义宿主 App Host Key 的签发、存储、HMAC 签名校验、重放防护、轮换与吊销行为，作为分发面所有服务端到服务端与 SDK 主动请求的统一鉴权基础。

## ADDED Requirements

### Requirement: Host Key 签发格式与一次性明文
创建 Host Key SHALL 生成 `host_key = "hk_" + base32(15 字节随机)`（共 27 字符）与 `secret = base64url(32 字节随机)`；`secret` 明文只在创建或轮换的响应中返回一次；服务端只存 `secret_hash`（argon2id）与 `sign_key_enc`（`sign_key` 经 KMS 信封加密）。

#### Scenario: 创建响应
- **WHEN** 租户宿主管理员为宿主 H 创建 production 环境 Host Key
- **THEN** 响应含匹配 `^hk_[A-Z2-7]{24}$` 的 `host_key` 与 43 字符的 `secret`，再次读取该 key 详情不返回 `secret`

#### Scenario: 库内无明文
- **WHEN** 查询 `mp_identity.host_app_key` 该行
- **THEN** 各列中均不出现 `secret` 明文或 `sign_key` 明文

### Requirement: 签名密钥派生
签名密钥 SHALL 为 `sign_key = HKDF-SHA256(ikm = secret, salt = host_key, info = "mp-host-sign-v1")`，输出 32 字节。IKM 和 salt 使用交付字符串的 UTF-8 字节。宿主与 SDK 以同一算法派生，服务端与客户端派生结果 MUST 一致。

#### Scenario: 固定向量
- **WHEN** 以仓库 fixture 中固定的 `host_key`、`secret` 派生 `sign_key`
- **THEN** 服务端与 Rust、Kotlin、Swift、TS 客户端实现得到相同的 32 字节十六进制值

### Requirement: 每宿主环境的密钥数量
每个 (宿主 App, environment) SHALL 至多有 1 把 `active` 与 1 把 `rotating` Host Key；已存在 `active` 时再次创建 MUST 返回 `TenantQuotaExceeded`（1304，`details.quota.name = "host_keys"`）。

#### Scenario: 重复创建
- **WHEN** 宿主 H 的 production 环境已有 active key 时再次调用创建
- **THEN** 响应 `code=1304` 且 `details.quota.name="host_keys"`

### Requirement: Host Key 轮换宽限
轮换 SHALL 新建 `active` key 并把原 `active` key 置为 `rotating`、`expires_at = now + 7 天`；若轮换前已存在 `rotating` key，该 key MUST 立即变为 `revoked`；`active` 与 `rotating` key 签名均被接受，`host_key_expirer` 在 `expires_at` 过后把 `rotating` 置为 `revoked`。

#### Scenario: 宽限期内双 key 可用
- **WHEN** 轮换后第 3 天分别用新 key 与旧 key 正确签名调用 `dist.launch.check`
- **THEN** 两次请求都通过签名校验

#### Scenario: 宽限期结束
- **WHEN** 轮换 7 天后 `host_key_expirer` 运行，随后用旧 key 签名请求
- **THEN** 旧 key `state=revoked`，请求返回 `code=3400`

#### Scenario: 连续两次轮换
- **WHEN** 在已有 rotating key K1 时再次轮换 active key K2
- **THEN** K1 立即 `revoked`，K2 变为 `rotating`，新 key K3 为 `active`

### Requirement: Host Key 立即吊销
吊销 SHALL 把 key 立即置为 `revoked` 并同步删除 `mp:hostkey:{host_key}` 缓存与进程内 `sign_key` 缓存；吊销后的任何签名请求 MUST 返回 `HostKeyInvalid`（3400）。

#### Scenario: 吊销后立即调用
- **WHEN** key 被吊销后 1 秒内用该 key 正确签名调用 `dist.events.batch`
- **THEN** 响应 `code=3400`

### Requirement: 规范串与 HMAC 算法
签名 SHALL 为 `lowercase_hex(HMAC-SHA256(sign_key, METHOD + "\n" + path + "\n" + canonical_query + "\n" + ts + "\n" + lowercase_hex(sha256(body))))`。规范化查询时先按表单语义解码，排除 `sign`，按 key 的 UTF-8 字节序稳定排序，再对 key 和 value 进行 RFC 3986 编码。相同 key 的值 MUST 保持原序。路径和时间戳保留原文，GET 使用空 body。query 位置（`host`、`ts`、`sign`）与头位置（`X-Host-Key`、`X-Host-Ts`、`X-Host-Sign`）MUST 使用同一算法。

#### Scenario: 与 openssl 对照
- **WHEN** 以固定 method、path、query、ts、body 计算签名
- **THEN** 结果与 `openssl dgst -sha256 -hmac` 对同一规范串的输出一致

#### Scenario: query 乱序
- **WHEN** 客户端以 `b=2&a=1` 顺序发送 query 并按规范串（`a=1&b=2`）签名
- **THEN** 校验通过

#### Scenario: 篡改 body
- **WHEN** 签名后修改 body 中任一字节
- **THEN** 响应 `code=3401`

### Requirement: 签名校验错误与时间窗
签名中间件 SHALL 在缺少 Host Key 或 key 不存在、已吊销时返回 `HostKeyInvalid`（3400）；`ts` 不是整数秒或 `|now − ts| > 300`（`HOST_SIGN_WINDOW_SECS`）时返回 `SignatureInvalid`（3401，`details.reason = "stale"`）；签名不符返回 3401；请求体超过 1 MiB 返回 `InvalidParams`（1001）。

#### Scenario: 恰好 300 秒
- **WHEN** `ts = now − 300`
- **THEN** 时间窗校验通过；`ts = now − 301` 时返回 `code=3401` 且 `details.reason="stale"`

#### Scenario: 缺少 Host Key
- **WHEN** POST 请求不带 `X-Host-Key`
- **THEN** 响应 `code=3400`

### Requirement: 签名重放防护
签名校验通过后系统 SHALL 以 `SET mp:hostsig:{sign} NX EX 600` 记录签名，同一签名再次出现返回 `SignatureInvalid`（3401，`details.reason = "replay"`）；Redis 不可用时 MUST 跳过重放检查放行请求，并递增 `mp_host_sig_replay_check_skipped_total`。

#### Scenario: 原样重发
- **WHEN** 同一已通过的请求在 10 秒后原样重发
- **THEN** 响应 `code=3401` 且 `details.reason="replay"`

#### Scenario: Redis 断开
- **WHEN** Redis 不可达时原样重发同一请求
- **THEN** 请求被放行，指标 `mp_host_sig_replay_check_skipped_total` 增加 1

### Requirement: 宿主与租户状态拦截
签名校验 SHALL 在宿主 App `state=suspended` 时返回 `HostAppSuspended`（3403）；租户 `suspended` 时除 `dist.launch.check`（返回 `allowed=false, reason=suspended`）外的签名接口返回 `TenantSuspended`（1301）。

#### Scenario: 宿主封禁
- **WHEN** 宿主 App 被封禁后以其有效 key 签名调用 `dist.device.register`
- **THEN** 响应 `code=3403`

#### Scenario: 租户封禁时启动检查
- **WHEN** 租户 `suspended` 后以有效签名调用 `dist.launch.check`
- **THEN** HTTP 200，`data.allowed=false`、`data.reason="suspended"`、`data.action="keep"`

### Requirement: 宿主上下文注入
签名校验通过后系统 SHALL 以 Host Key 所属宿主推出租户上下文（`tenant_id = host_app.tenant_id`，非系统管理员）并携带 `host_app_id`、`host_key_id`、`environment`；`last_used_at` MUST 异步更新且每个 key 每分钟最多写一次。

#### Scenario: 租户上下文来自宿主
- **WHEN** 租户 A 宿主的 key 签名请求中 body 携带租户 B 的资源标识
- **THEN** 请求只能看到租户 A 的数据（RLS 下租户 B 资源 0 行）

#### Scenario: last_used_at 限频
- **WHEN** 同一 key 在 1 分钟内成功签名 100 次
- **THEN** `host_app_key.last_used_at` 在该分钟内最多被更新 1 次

### Requirement: 宿主封禁的令牌联动
宿主 App 封禁 SHALL 写入撤销任务（原因 R8 `host_app_suspended`）并由后台在完成后使该宿主全部清单令牌、设备会话与 refresh 族失效；解封 MUST NOT 恢复已吊销的令牌。

#### Scenario: 封禁后清单令牌
- **WHEN** 宿主封禁且撤销任务完成后，用该宿主设备的 `mpmt_` 请求清单
- **THEN** 响应非 2xx（`code=3403` 或 `code=3404`），解封后同一令牌仍返回 `code=3404`

### Requirement: 密钥操作审计且不记明文
Host Key 创建、轮换、吊销与宿主 App 创建、封禁、解封 SHALL 写 `audit_log`（动作 `host_key.create|rotate|revoke`、`host_app.create|suspend|unsuspend`），只记录 key id 与掩码，MUST NOT 出现 `secret` 或 `sign_key` 明文；签名失败不写审计，只计 `mp_host_signature_failures_total`。

#### Scenario: 轮换审计
- **WHEN** 轮换 Host Key 后查询审计
- **THEN** 存在 `action=host_key.rotate` 行，`before`/`after` 中无 `secret` 明文

#### Scenario: 签名失败不写审计
- **WHEN** 发送 10 次签名错误的请求
- **THEN** `audit_log` 无新增行，`mp_host_signature_failures_total` 增加 10
