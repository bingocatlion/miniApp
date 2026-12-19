# Spec Delta

## Purpose

定义分发面清单访问令牌 `mpmt_`、清单响应与灰度分桶、启动前检查与启动票据 `mplt_` 的服务端行为，以及供 F 退出演示的开发种子工具，使宿主在 dimina 原样请求清单的约束下仍能强制执行下架与封禁。

## ADDED Requirements

### Requirement: 清单令牌格式与签发
清单令牌 SHALL 为 `mpmt_` + 无填充 base64url(32 字节 CSPRNG)（只含 `[A-Za-z0-9_-]`），服务端只存 SHA-256，绑定 `host_app_id` 与 `device_key_id`。有效期取 `MANIFEST_TOKEN_TTL_DAYS`，默认 30 天。`dist.device.register` 在同一事务内签发首个令牌。

#### Scenario: 令牌字符集
- **WHEN** 设备注册返回 `manifest_token`
- **THEN** 令牌匹配 `^mpmt_[A-Za-z0-9_-]{43}$`，`mp_dist.manifest_token` 中只有其 SHA-256

### Requirement: 清单令牌校验
`dist.manifest.get` SHALL 只以 query `mt` 鉴权，`ts`、`sign` 即使存在且错误也 MUST NOT 影响结果；令牌缺失、不存在、过期、已吊销、所属设备已吊销返回 `ManifestTokenInvalid`（3404，`details.reason ∈ {invalid, expired, revoked, device_revoked, host_mismatch}`）；宿主 App 封禁返回 `HostAppSuspended`（3403）。所有失败为非 2xx 且带标准信封。

#### Scenario: 附带错误签名
- **WHEN** 以有效 `mt` 与错误的 `ts`、`sign` 请求清单
- **THEN** 返回 HTTP 200 与清单数据

#### Scenario: 无 mt
- **WHEN** 请求清单不带 `mt`
- **THEN** HTTP 401，信封 `code=3404`、`details.reason="invalid"`

#### Scenario: 过期令牌
- **WHEN** 在默认配置下使用签发 30 天零 1 秒后的令牌
- **THEN** 返回 `code=3404` 且 `details.reason="expired"`

### Requirement: 清单状态判定顺序
清单 SHALL 按固定顺序判定：租户 `suspended` → `MiniAppDelisted`（3301）；小程序 `suspended` → `MiniAppSuspended`（3001），`tombstoned` 或不存在 → `MiniAppNotFound`（3000）；`listing ∈ {delisted, tenant_offline, platform_offline}` → 3301；`unlisted` → `NotInRollout`（3302，`reason=not_released`）；本宿主未绑定 → 3302（`reason=host_not_bound`）。

#### Scenario: 租户封禁
- **WHEN** 租户被封禁后请求其小程序清单
- **THEN** HTTP 404，`code=3301`

#### Scenario: 未绑定宿主
- **WHEN** 小程序已上架但未批准与本宿主绑定
- **THEN** `code=3302` 且 `details.reason="host_not_bound"`，响应不含其他宿主信息

### Requirement: 灰度分桶
清单 SHALL 计算 `bucket = xxh64(device_hash ‖ miniapp_id 的 16 字节, seed 0) % 100`：存在 candidate 且 `bucket < candidate.ratio` 时返回 candidate，否则返回 stable；只有 candidate 且未命中返回 `NotInRollout`（3302，`reason=not_in_bucket`）。同一设备对同一小程序的结果 MUST 稳定，ratio 增大时已命中设备 MUST 仍命中。

#### Scenario: 固定向量
- **WHEN** 以仓库中 20 组固定 `(device_hash, miniapp_id)` 计算 bucket
- **THEN** 结果与 golden 文件逐组一致

#### Scenario: 分布均匀
- **WHEN** 对 10 万个合成 `device_hash` 在 ratio ∈ {1, 5, 20, 50, 99} 下计算命中率
- **THEN** 每个 ratio 的命中率与 ratio 偏差 ≤ 1 个百分点

#### Scenario: 放量单调
- **WHEN** ratio 从 20 提高到 50
- **THEN** ratio 20 时命中 candidate 的设备在 ratio 50 时全部仍命中

### Requirement: dimina 版本过滤
所选版本 `min_dimina` 高于设备最近上报的 dimina 版本时，若所选为 candidate 且 stable 满足则 SHALL 回落 stable，否则返回 `NotInRollout`（3302，`reason=dimina_too_old`，`details.min_dimina`）；设备无上报版本时视为满足并计数 `mp_dimina_version_missing_total`。

#### Scenario: 回落 stable
- **WHEN** 设备命中 candidate（`min_dimina=1.9.0`），上报 dimina 1.8.0，stable 无要求
- **THEN** 返回 stable 版本

#### Scenario: 无可回落
- **WHEN** 只有 stable 且其 `min_dimina=1.9.0`，设备上报 1.8.0
- **THEN** `code=3302`、`details.reason="dimina_too_old"`、`details.min_dimina="1.9.0"`

### Requirement: 清单响应内容
成功清单 SHALL 返回信封 `data{schema_version:1, appId, name, path:"", versionCode, versionName, packageUrl, sha256, size, minDimina?, capabilities[], scopes[]}`，`appId` 原样回显请求所用标识，`packageUrl` 为 10 分钟有效的签名 URL，Web 设备另含 `webBaseUrl`；响应头 MUST 含 `Cache-Control: no-store`。

#### Scenario: 别名请求
- **WHEN** 用别名 `demo_app` 请求清单
- **THEN** `data.appId="demo_app"`

#### Scenario: Web 设备
- **WHEN** `platform=web` 的设备与 `platform=android` 的设备分别请求同一清单
- **THEN** 前者 `data.webBaseUrl` 存在，后者不存在

#### Scenario: 不缓存
- **WHEN** 请求任一清单
- **THEN** 响应头 `Cache-Control: no-store`

### Requirement: 清单限流
清单 SHALL 按每令牌 60 rpm、每来源 IP 1200 rpm、每宿主 App 20000 rpm（`DIST_MANIFEST_RPM_PER_HOST` 可配）限流，超限返回 `RateLimited`（1005）并带 `Retry-After`。

#### Scenario: 单令牌超限
- **WHEN** 同一令牌 1 分钟内第 61 次请求
- **THEN** 返回 `code=1005` 且响应含 `Retry-After`

### Requirement: 清单令牌轮换
`dist.manifest_token.rotate{device_key_ref}` SHALL 要求 Host 头签名与设备签名（`X-Device-Sign = base64url(Ed25519(device_priv, "mp-mt-rotate\n" ‖ device_key_ref ‖ "\n" ‖ ts))`，`|now − ts| ≤ 300s`）。新令牌按 `MANIFEST_TOKEN_TTL_DAYS` 签发。该设备其余未吊销令牌取原截止时刻与轮换时刻加 `MANIFEST_TOKEN_OVERLAP_DAYS` 中的较早值，默认重叠期为 7 天。未吊销令牌超过 2 个时吊销最旧的。

#### Scenario: 新旧并存
- **WHEN** 在默认配置下，令牌 T1 剩余 5 天时轮换得到 T2
- **THEN** T1 与 T2 都能成功请求清单，T1 在原到期时刻后失效

#### Scenario: 第三个令牌
- **WHEN** 设备已有 T1、T2 未吊销，再次轮换得到 T3
- **THEN** T1 被吊销并返回 `code=3404`，T2、T3 有效

#### Scenario: 设备签名错误
- **WHEN** Host 签名正确但 `X-Device-Sign` 不符
- **THEN** 返回 `code=3401`，不签发新令牌

### Requirement: 启动检查判定
`dist.launch.check{app_id, device_key_ref, installed_version_code?}`（Host 头签名）SHALL 以 HTTP 200 返回判定：租户或小程序 suspended → `allowed=false, reason=suspended, action=keep`；不存在、tombstoned、`tenant_offline`、`platform_offline` → `reason=delisted, action=uninstall`；`delisted`、`unlisted` → `reason=delisted, action=keep`；未绑定 → `host_not_bound, keep`；所选版本 dimina 不满足且无可回落 → `dimina_too_old, keep`；否则 `allowed=true`。

#### Scenario: 平台强制下架
- **WHEN** 小程序 `listing=platform_offline` 时启动检查
- **THEN** `data{allowed:false, reason:"delisted", action:"uninstall", launch_ticket:null}`

#### Scenario: 开发者下架
- **WHEN** 小程序 `listing=delisted` 时启动检查
- **THEN** `data{allowed:false, reason:"delisted", action:"keep"}`

### Requirement: 启动票据与权威运行期配置
`allowed=true` 时系统 SHALL 签发 `mplt_` + base64url(32 字节) 启动票据（服务端只存 SHA-256，有效期取 `LAUNCH_TICKET_TTL_HOURS`，默认 24 小时），并返回规范 `app_id`（`mp_app_…`，别名启动时归一）、`path`、`capabilities[]`、`scopes[]`、`allowed_domains{request[], upload[], download[], socket[]}`。`allowed=false` 时 `launch_ticket` 为 null。

#### Scenario: 别名启动
- **WHEN** 在默认配置下以别名 `demo_app` 启动检查且允许启动
- **THEN** `data.app_id` 以 `mp_app_` 开头，`data.launch_ticket` 以 `mplt_` 开头，`ticket_expires_at` 为 24 小时后

#### Scenario: 运行期配置
- **WHEN** 小程序已批准能力 `["file"]`、scope `["openid"]`、request 域名白名单 `["api.example.com"]`
- **THEN** 响应 `capabilities=["file"]`、`scopes=["openid"]`、`allowed_domains.request=["api.example.com"]`

### Requirement: 启动检查设备约束与限流
启动检查 SHALL 要求 `device_key_ref` 属于本宿主且 `active`，否则返回 `HostKeyInvalid`（3400，`reason=device_unknown`）。记录请求头 `X-Dimina-Version` 供清单 dimina 过滤使用（30 天）。每设备按 `DIST_LAUNCH_CHECK_RPM_PER_DEVICE` 限流，默认 30 rpm，超限返回 1005。结果不写审计，只计 `mp_launch_check_total{allowed,reason}`。

#### Scenario: dimina 版本记忆
- **WHEN** 设备以 `X-Dimina-Version: 1.8.0` 启动检查后请求清单
- **THEN** 清单按 1.8.0 做 dimina 过滤

#### Scenario: 每设备限流
- **WHEN** 在默认配置下，同一设备 1 分钟内第 31 次启动检查
- **THEN** 返回 `code=1005`

### Requirement: 演示数据种子工具
`mp-server seed sample-app` SHALL 仅在 `RUN_MODE ∈ {development, staging}` 运行，从 dimina 示例包幂等创建租户、`user_source=host` 的宿主 App 与 Host Key、小程序、已校验版本、宿主绑定与 100% stable 发布行，并只在首次创建时打印一次 Host Key secret；其他 `RUN_MODE` MUST 以非零码退出且不写库。

#### Scenario: 生产环境拒绝
- **WHEN** `RUN_MODE=production` 时执行 `mp-server seed sample-app`
- **THEN** 进程以非零退出码结束，数据库无新增行

#### Scenario: 种子后可启动
- **WHEN** 在 development 执行种子后，用打印的 Host Key 注册设备并调用 `dist.launch.check`
- **THEN** 返回 `allowed=true` 与 `mplt_` 票据，随后清单请求返回 stable 版本与可下载的 `packageUrl`

#### Scenario: 重复执行
- **WHEN** 连续执行两次种子
- **THEN** 第二次不新增租户、宿主、小程序或发布行，也不重新打印 secret
