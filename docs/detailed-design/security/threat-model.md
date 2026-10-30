# 威胁模型（STRIDE，按信任边界）

> 版本 v0.1 · 2026-10-29 · 方法：STRIDE，按信任边界（TB）逐面列表；每条威胁映射到 `_conventions/`、`db/`、`api/catalog.md` 中的具体契约项。
> [参: `docs/agent-base/detailed-design/security/threat-model.md`（结构、TB-06/07/08 条目）、`adr/0005-postgres-rls.md`、`adr/0014-observability-and-logging-policy.md`]。dimina 运行时事实来自 `dimina/docs/{Host-Package-Management.md,MiniProgram-Update.md,API-Reference.md}`。
> 状态：详细设计草案；本文不是渗透结论。风险为"高"的条目 100% 映射到契约或路线任务。

## 1. 资产

| ID | 资产 | 属主模块 | 机密 | 完整 | 可用 |
|---|---|---|---|---|---|
| A1 | 控制台会话 JWT（三 aud）、refresh 会话、TOTP 密钥 | mp-identity | 高 | 高 | 中 |
| A2 | 终端用户 `mpat_`/`mprt_`、`device_key` 私钥（端侧）、`host_user_token` | mp-auth / SDK | 高 | 高 | 高 |
| A3 | `app_secret`、OAuth `client_secret`、`private_key_jwt` 公钥、webhook 密钥 | mp-miniapp / mp-auth | 极高 | 高 | 中 |
| A4 | Host Key secret（HMAC 派生源）、清单令牌 `mpmt_`、启动票据 `mplt_`、CDN 签名密钥 `CDN_SIGN_KEY_REF` | mp-identity / mp-dist | 极高 | 高 | 高 |
| A5 | 小程序包（zip）、`package_artifact.sha256`、清单 | mp-miniapp / mp-release / mp-dist | 中 | 极高 | 高 |
| A6 | 发布状态（release 槽、version_code、listing）、审核裁决 | mp-release / mp-review | 中 | 极高 | 高 |
| A7 | 终端用户 PII（phone_e164、email、nickname、avatar）、`openid/unionid` 映射、consent | mp-auth | 高 | 高 | 中 |
| A8 | 用户文件（`files.scope=miniapp_user`）、Store 同步数据 | mp-server §14.1–§14.2 | 高 | 高 | 中 |
| A9 | 审计日志、审批记录 | mp-server §14.4、§14.6 | 高 | 极高 | 中 |
| A10 | 租户配置（套餐、审核模式、域名、品牌）、Casbin 策略 | mp-saas / identity | 中 | 极高 | 高 |
| A11 | OAuth 签名密钥（KMS）、JWT 密钥（三 aud） | mp-auth / KMS | 极高 | 极高 | 高 |
| A12 | 分析事件、搜索索引（投影，可重建） | mp-analytics / mp-search | 中 | 中 | 低 |

## 2. 信任边界总览

```mermaid
flowchart LR
    subgraph JS["小程序 JS（不可信代码，dimina 沙箱）"]
        MP["小程序逻辑层 logic.js"]
    end
    subgraph HOST["宿主 App（半可信：拥有 Host Key、设备）"]
        DM["dimina 运行时"]
        SDK["mp-sdk 内核 + ext 模块（MPAuth/MPRequest/...）"]
    end
    subgraph PF["mp-server 集群（可信）"]
        API["api 角色（dev/tenant/admin/public）"]
        DIST["dist 角色（/v1/dist）"]
        AUTH["auth 角色（/oauth2、/v1/open）"]
        WK["worker（校验、outbox、清理）"]
        PG[("PG17 RLS")]
        RD[("Redis")]
        S3[("S3/MinIO")]
    end
    CDN["CDN（签名 URL）"]
    DEV["开发者服务器（半可信：持 client_secret）"]
    CON["三个控制台（浏览器）"]
    MP -->|"TB-A extBridge"| SDK
    DM -->|"TB-B 清单 GET mt 令牌"| DIST
    SDK -->|"TB-B launch.check 与设备注册"| DIST
    DM -->|"TB-C 下载 packageUrl"| CDN
    SDK -->|"TB-D 设备会话 / PKCE"| AUTH
    MP -->|"TB-E mp.request 白名单域"| DEV
    DEV -->|"TB-F client auth / token"| AUTH
    AUTH -->|"TB-G Webhook HMAC"| DEV
    CON -->|"TB-H JWT per aud"| API
    API --> PG
    WK -->|"TB-I 包校验 / zip 解析"| S3
    CDN --> S3
```

## 3. STRIDE 表（按面）

缓解列中的编号指向：`EC-xxxx` = `error-codes.md` 错误码；`API §n` = `api-conventions.md`；`DB §n` = `db/schema.md`；`SM §n` = `db/state-machines.md`。

### TB-A 小程序 JS ↔ 宿主 SDK（extBridge）

dimina 事实：小程序通过 `wx.extBridge / extOnBridge / extOffBridge` 调用宿主扩展模块（API-Reference.md §第三方扩展 Bridge）；`wx.login / getUserInfo / authorize` 无原生处理器，由 `@mp/miniapp-sdk` 映射到 `MPAuth`。

| ID | STRIDE | 威胁 | 资产 | 缓解 | 风险 | 映射 |
|---|---|---|---|---|---|---|
| TA-1 | S | 小程序自报 `appId`/`tenant` 调 ext 模块冒充他程序 | A2、A7 | dimina ext 处理器拿不到 appId（R28）：SDK 只信 `launch.check` 签发、经启动 query `__mpt` 传入的启动票据 `mplt_`，本地票据表反查 appId（Harmony / Android / Web 再与 dimina 注册的 appId 交叉校验）；JS 传入的 appId 一律忽略 | 高 | `sdk/ext-bridge-protocol.md`、R28 |
| TA-2 | E | 小程序调用未声明能力（如 `MPFile` 未批准） | A8 | 桥层按 `miniapp.capabilities`（随清单下发 `data.capabilities`）拒绝，返回 `CapabilityNotDeclared`（EC-3004） | 高 | DB §6 `capabilities`；SM §4 `capabilities_approved` |
| TA-3 | I | 小程序读取 SDK 内 token / verifier 副本 | A2 | token 永不经桥返回 JS；PKCE verifier 仅随 `code` 一次性交付（D13），SDK 副本 60s 后清零 | 高 | `01-review` D13 |
| TA-4 | T | 订阅事件回调被伪造（`extOnBridge` 重放登录态变化） | A2 | 事件单向；状态变化以服务端 `/oauth2/session` 为准 | 中 | [新] |
| TA-5 | D | 小程序高频桥调用耗尽宿主资源 | 可用 | SDK 桥层每小程序 200 次/秒令牌桶 默认值；超限返回 `RateLimited`（EC-1005） | 中 | [新] |

### TB-B / TB-C 宿主终端 ↔ 分发面 / CDN

dimina 事实：`updateManifestUrl` 用 GET 原样拉清单，只能带 query，无 header 钩子，iOS / Web 复用旧 URL（R26）；清单失败时继续运行本地包（R27）；`versionCode` 更高才覆盖；`sha256` 可选校验（平台必填）；内置更新器不做签名、灰度、大小上限。

| ID | STRIDE | 威胁 | 资产 | 缓解 | 风险 | 映射 |
|---|---|---|---|---|---|---|
| TB-1 | S | 伪造或盗用清单令牌拉取他租户 / 他宿主清单 | A5 | 清单令牌 `mpmt_`（32 字节随机、库内只存 sha256、绑定 host_app + 设备、30 天、可吊销）；只返回该宿主已绑定的小程序；每令牌 60 rpm、每 IP 限流；无效 → `ManifestTokenInvalid`（EC-3404）非 2xx。令牌泄露的影响限于读取该宿主已上架清单（包本身经 CDN 签名 URL 也可下载），不能写入 | 高 | API §1、DB §9、R26 |
| TB-2 | T | 重放旧清单（降级攻击） | A5、A6 | dimina 只升不降（`versionCode` 单调）；回滚铸新号（SM §1 `:rollback`）；清单 `Cache-Control: no-store` | 高 | SM §1；API §9 |
| TB-2a | E | 下架 / 封禁后终端继续运行本地包（清单失败时 dimina 不停止） | A6 | `dist.launch.check` 每次启动前必调，`allowed=false` 拒绝启动、`action=uninstall` 卸载；离线缓存 24h 且 `allowed=false` 不过期 | 高 | catalog §6、R27 |
| TB-2b | S | 伪造或复用启动票据冒充他小程序调用桥 | A2、A7 | 票据 `mplt_` 随机 32 字节、绑定 miniapp + 设备、24h；SDK 本地表反查，未知 / 过期票据拒绝 | 中 | R28 |
| TB-3 | T | 篡改 zip（CDN 投毒、中间人） | A5 | 清单 `sha256` 必填，dimina 校验；CDN 签名 URL 10 分钟（`CDN_SIGN_KEY_REF`）；HTTPS only | 高 | `Z 节`、API §9 |
| TB-4 | I | 清单泄露未上架 / 灰度版本给非目标设备 | A6 | 分桶 `xxh64(device_hash ‖ miniapp_id) % 100 < ratio`，`device_hash = HMAC(tenant_key, device_id)`；非目标返回 `NotInRollout`（EC-3302） | 中 | `dist.manifest.get` |
| TB-5 | D | 清单洪泛 | 可用 | 每清单令牌 60 rpm、每 IP 1200 rpm、每宿主清单 ≥ 20000 rpm（默认值）；搜索每宿主 3000 rpm；进程内 10s + Redis 300s 发布快照缓存（key `mp:{tenant}:manifest:{miniapp_id}`） | 高 | API §5 |
| TB-6 | S | 批量注册设备试探灰度桶 | A6 | 清单不再接受 `device` 参数，分桶用令牌绑定设备的 `device_hash`；`device:register` 需 Host 签名并按 Host Key 限流；分桶结果不可枚举 | 低 | [新] |
| TB-7 | I | 签名 URL 被分享导致包外泄 | A5 | `packageUrl` 10 分钟 TTL，Web `webBaseUrl` 前缀签名 24h；URL 绑定 `storage_key` / 前缀与过期；包不含密钥（静态扫描规则 `secret_leak`） | 低 | §5 |

### TB-D 宿主 SDK ↔ 授权中心（设备会话、PKCE）

| ID | STRIDE | 威胁 | 资产 | 缓解 | 风险 | 映射 |
|---|---|---|---|---|---|---|
| TD-1 | S | 从宿主 App 中窃取 `mpat_` 冒充用户 | A2 | 不透明 token 15 分钟；绑定 `(tenant, app_id, user, scope)`；正结果缓存 ≤ 60s 但撤销时同步删除缓存键，撤销 ≤ 5s 可见 | 高 | DB §10 `access_token`、V 节 |
| TD-2 | S | 窃取 `mprt_` 长期冒充 | A2 | 族 generation 轮换；重用旧 generation → 整族吊销 `OAuthRefreshReuse`（EC-3415）+ Webhook `authorization.revoked` | 高 | SM §7 |
| TD-3 | T | 授权码截获（小程序 JS → 开发者服务器途中） | A2 | PKCE S256 强制（`code_challenge_method='S256'` CHECK）；code 60s、一次性；二次使用吊销派生族（SEQ-01） | 高 | DB §10 `authorization_code` |
| TD-4 | E | 设备会话被另一宿主 App 复用 | A2 | `device_key UNIQUE (host_app_id, device_hash)`；设备会话绑定 `host_app_id`，跨宿主 `TokenInvalid`（EC-1102） | 高 | DB §10 |
| TD-5 | R | 用户否认授权 | A7 | `consent(granted_at, scopes)` + 审计；同意页为 SDK 原生 UI 非 WebView | 低 | DB §10 `consent` |
| TD-6 | D | token 端点被打 | 可用 | 每客户端 300 rpm；`sign_in_throttle`（5 次验证码、10 次锁 15 分钟） | 中 | API §5 |

### TB-E / TB-F / TB-G 开发者服务器（mp.request 白名单、客户端认证、Webhook）

| ID | STRIDE | 威胁 | 资产 | 缓解 | 风险 | 映射 |
|---|---|---|---|---|---|---|
| TE-1 | I | 小程序把用户 token 发到任意域名（钓鱼后端） | A2 | `mp.request` 只允许 `oauth_client.allowed_domains.request[]`；SDK 仅向白名单附 `Authorization: Bearer mpat_`；非白名单 `OAuthDomainNotAllowed`（EC-3416） | 高 | V 节、DB §10 |
| TF-1 | S | 流氓开发者服务器用他人 `client_id` 换 token | A3 | `client_secret_basic` / `private_key_jwt`；`ip_allowlist` 对 `client_credentials` 与 `code2session` 生效；`OAuthInvalidClient`（EC-3410） | 高 | catalog §7 |
| TF-2 | E | 超申请范围 scope | A7 | `declared_scopes ⊆ approved_scopes`（发布门禁）；运行期 `OAuthInvalidScope`（EC-3412）；租户 `auth_policy.disabled_scopes` | 中 | SM §4 |
| TF-3 | I | `phone` 二次确认绕过 | A7 | `open.users.phone` 需 client token + `phone` scope，且该用户 10 分钟内为本小程序重新确认过 `phone`（存在含 `phone` 的新签用户 access token，`services/mp-auth.md` §14），否则 3413；每次写审计 | 高 | catalog §8 |
| TG-1 | S | 伪造 Webhook 触发开发者侧动作 | A3 | `X-MP-Signature: t=,v1=HMAC-SHA256(secret, ts.body)`；接收方校验 300s 窗 默认值；`event_id` 唯一 | 高 | catalog §8 |
| TG-2 | D | Webhook 端点被当作放大器（SSRF） | 可用 | `webhook_url` 必须 https、公网 IP、禁内网/链路本地段；6 次重试上限；50 次失败 `disabled` | 中 | catalog §8 |

### TB-H 控制台（dev / tenant / ops）

| ID | STRIDE | 威胁 | 资产 | 缓解 | 风险 | 映射 |
|---|---|---|---|---|---|---|
| TH-1 | E | 开发者 JWT 访问租户 / 运营面 | A1、A10 | aud 互不通用（`mp-dev`/`mp-tenant`/`mp-ops`，密钥分离 `JWT_SECRET_*`）；中间件 `Auth` 校验 aud | 高 | API §1；`authn-authz.md` |
| TH-2 | S | 运营账号被钓鱼 | A9、A10 | 强制 TOTP（`MfaRequired` EC-1104）；30 分钟会话；企业网入口 | 高 | Y 节 |
| TH-3 | T | 单人执行高危动作（强制下架、封禁租户） | A6、A10 | `approval` 双人（`ck_two_person`），`SecondApprovalRequired`（EC-3902）；24h 过期 | 高 | DB §11、SM §8 |
| TH-4 | E | 审核员审本人提交 | A6 | `trg_review_no_self` + 服务层 `ReviewerConflict`（EC-3202） | 中 | DB §7 |
| TH-5 | R | 操作抵赖 | A9 | 所有状态转换写 `audit_log`（actor、before/after、request_id、ip） | 中 | SM 总则 |
| TH-6 | I | 跨租户读取（漏写谓词） | 全部 | RLS `p_tenant_isolation` 失败关闭；`TenantTx` 首句 `set_config`；仓储契约测试"未设租户 → 0 行" | 高 | DB §12 |

### TB-I 包流水线（上传 → worker 校验 → S3）

| ID | STRIDE | 威胁 | 资产 | 缓解 | 风险 | 映射 |
|---|---|---|---|---|---|---|
| TI-1 | T | zip-slip（`../` 路径逃逸） | 平台 | 校验器拒绝任何含 `..`、绝对路径、符号链接的条目；只在内存 / 临时目录解析不落盘执行 | 高 | Z 节、EC-3100 |
| TI-2 | D | zip 炸弹 / 文件数爆炸 | 可用 | 解压前检查声明总大小 ≤ `max_total_pkg_mb × 4`、单条目压缩比 > 100 拒绝；文件数 ≤ 5000；worker 每任务 120s 超时（`services/mp-miniapp.md` §7） | 高 | EC-3101 |
| TI-3 | S | `project.config.json.appid` 与路径 appId 不符 | A5 | `PackageAppIdMismatch`（EC-3102） | 中 | Z 节 |
| TI-4 | T | 包内恶意脚本（eval、动态加载远程代码、未白名单域名） | A2、A7 | 静态扫描规则集（§5）→ `scan_report`；fail → `PackageScanFailed`（EC-3105） | 高 | DB §6 |
| TI-5 | I | 包含密钥明文 | A3 | 规则 `secret_leak`（AppSecret、平台 token 前缀、AKIA、私钥块）→ fail | 中 | §5 |
| TI-6 | T | 对象存储中包被替换 | A5 | 发布门禁 `package_integrity`（HEAD 校验 sha256+size）；S3 版本化；桶策略只允许 worker 写 | 高 | SM §4 |

### TB-P2P / E2EE（可选，P7）

| ID | STRIDE | 威胁 | 缓解 | 风险 |
|---|---|---|---|---|
| TP-1 | E | 直连绕过服务端审核 / 配额 | peer 证书由授权中心签发、可吊销；同租户同宿主限制；租户可禁 `p2p` scope | 高 |
| TP-2 | I | E2EE 会话内容无法审核 | 协议 `encryption_mode` 显式；E2EE 会话禁机器人与索引；文案按 agent-base ADR-0012 | 中 |

## 4. 滥用案例

| 案例 | 攻击路径 | 检测 | 阻断链 |
|---|---|---|---|
| 恶意小程序包 | 开发者上传含 `eval(fetch(...))` 的 logic.js → 请求上线 | 静态扫描 fail；租户审核 checklist；平台抽审 | TI-4 → EC-3105；上线后 `tenant.apps.force_offline` / 平台双人强制下架 → 清单 `MiniAppDelisted` |
| 租户间泄露 | 构造 `X-Tenant-Id` 或猜测 `app_id` 访问他租户 | 非 system tenant 忽略 `X-Tenant-Id`；RLS 0 行；审计 `TenantAccessDenied`（EC-1302）计数告警 | TH-6 |
| 宿主内 token 窃取 | root 设备读取 SDK 存储 | `device_key` 私钥在系统安全存储；token 15 分钟；异常设备上报 `dist.host_sessions.revoke` → 设备族吊销 | TD-1/TD-2 |
| 下架后继续使用 | 用户断网或宿主不调清单，继续打开已下架小程序 | `launch.check` 拒绝；缓存的 `allowed=false` 不过期 | TB-2a |
| 清单重放 | 录制旧清单响应回放给设备 | `versionCode` 单调；签名含 `ts`；`no-store` | TB-2 |
| 流氓开发者服务器 | 拿到泄露 `client_secret` 批量换 token | `ip_allowlist`；`dev.oauth_client.secret.rotate`；token 端点限流；异常签发速率告警 `A-OAUTH-FAIL` | TF-1 |
| Webhook 伪造 | 向开发者 URL 发伪造 `release.published` | 开发者用 `@mp/server-sdk` 验签；`event_id` 幂等 | TG-1 |

## 5. 包静态扫描规则集（`scanner_version` 1）

规则的唯一定义在 `services/mp-miniapp.md` §7（结构类 violation）与 §8（扫描规则表，存 `mp_miniapp.scan_rule`，`severity ∈ {fail, warn}`）。本节只列威胁映射：

| 威胁 | 规则 id（mp-miniapp） | 严重度 |
|---|---|---|
| zip-slip / 符号链接 / 加密条目（TI-1） | `unsafe_path`、`symlink_forbidden`、`encrypted_entry` | fail |
| 缺必需文件 | `missing` | fail |
| appId 不符（TI-3） | `PackageAppIdMismatch`（EC-3102） | fail |
| 大小 / 文件数 / 炸弹（TI-2） | `size_exceeded`、`too_many_files`、`zip_bomb` | fail |
| 动态执行与远程代码（TI-4） | `eval_call`、`new_function`、`remote_script`（含 `importScripts(`、`document.write(`） | fail |
| 禁用 API | `forbidden_api` | fail / warn |
| 未白名单域名、IP 直连 | `external_domain`、`ip_literal_url` | warn |
| 密钥明文（TI-5） | `secret_leak` | fail |
| 混淆、超大文件 | `obfuscation_hint`、`oversize_asset`（单文件 > 2 MiB） | warn |

规则是 L0 纯函数（`PackageValidator::validate`），fixture 见 `testing/strategy.md`。

## 6. 隐私与 PII

| 事项 | 规则 |
|---|---|
| 存储 | PII 列只在 `mp_auth.mp_user`（`phone_e164`、`email`、`nickname`、`avatar_file_id`）与 `users`（控制台账号）；其他表只引用 `user_id` / `openid` |
| 手机 / 邮箱披露 | 仅经 `oauth.userinfo`（用户 token + `phone`/`email` scope）或 `open.users.phone`（client token + `reconfirm_each_time` 同意）；每次披露写 `audit_log(action='pii.reveal')` |
| `openid` / `unionid` | HMAC 派生、不可逆；日志按 B 类哈希 |
| `device_hash` | 服务端只存 `HMAC(tenant_key, device_id)`，不存原值（`ids-time-config.md` §1） |
| 用户删除 | `mp_user.state=deleted`：清 PII 列 → 撤销 consent / token / 设备族 → 文件标删 → `openid` 90 天后删（DB §14）；Webhook `user.deleted`；SLA 30 天 默认值 |
| 用户导出 | `open.authorizations.list` + 账户 H5"导出我的数据"（P5）→ `files.scope=export`，签名 URL 7 天 默认值 |
| 数据驻留 | 单区域（`01-review` §4）；企业版租户自有 S3 桶（D11）须同区域；跨境传输 v1 不支持 |
| 日志 | 不记 PII 原文（`ops/observability.md` 类 B/C/D） |
| 最小化 | `profile` scope 只返回昵称、头像、语言；`unionid` 仅同组织 |

## 7. 合规检查清单

- [ ] 用户协议 / 隐私政策在 SDK 登录页与同意页可达（P5）
- [ ] 同意页按 `scope_catalog.title_i18n / description_i18n` 逐项展示，`consent_required=true` 的 scope 不得静默
- [ ] 租户可禁用 `phone/email/unionid/store.sync/im.session/p2p/offline_access`（`tenant_disableable`）
- [ ] 审计保留 ≥ 365 天（`audit_retention_days`）且导出可用（`tenant.audit.export`）
- [ ] 删除请求 30 天内完成并有回执（`privacy.delete_user` 任务日志）
- [ ] 备份中的已删除用户数据在恢复后先重放删除水位（`ops/deployment.md` §12）
- [ ] 第三方依赖许可证白名单（MIT/Apache-2.0/BSD/ISC/MPL-2.0；`ffmpeg-linked` 文档标注 LGPL 义务）
- [ ] 境内域名 ICP 备案后解析（运维）
- [ ] 安全事件通报流程（`ops/deployment.md` §13 SEV1）

## 8. 安全测试要求

| 类别 | 工具 / 范围 | 门禁 |
|---|---|---|
| SAST | `cargo clippy -D warnings`（含 `clippy::unwrap_used` 于 handlers）；`eslint-plugin-security`（前端） | CI 阻断 |
| 依赖审计 | `cargo deny check`（advisories + licenses + bans：禁 sqlx、sea-orm、openssl-sys）[搬: `.github/workflows/rust.yml` deny/advisories]；`cargo audit`；`pnpm audit --audit-level high` | 高危 0 |
| Secret 扫描 | gitleaks on PR | 命中阻断 |
| 日志泄漏 | 敏感样本语料 + `sensitive_logging_contract_test.rs` 模式 [搬] | 命中 0 |
| 包校验 fuzz | `cargo fuzz` 对 `validate_package` 24h/季度 | 无 panic |
| 渗透范围 | P3 分发面签名 / 灰度；P5 `/oauth2` 全部端点（PKCE 降级、code 重放、refresh 重用、redirect 混淆、scope 提升）、`/v1/open` 越权（跨 openid、跨 app）、Webhook SSRF；P6 控制台（aud 交叉、CSRF、TOTP 绕过、双人审批绕过）；P7 IM / P2P | 每阶段 `security-review-receipt` |
| RLS 负例 | 关闭仓储谓词（故障注入开关）后跨租户读取仍 0 行 | L2 阻断 |
| 威胁模型更新 | 每阶段结束复核本表，新增面必须新增 TB | 阶段放行条件 |
