# 核心流程时序（含失败路径）

> 权威级别：流程设计（第 4 级）。每张图与对应服务文档一致：状态与守卫以 `db/state-machines.md` 为准，接口以 `api/catalog.md` 为准，错误码以 `_conventions/error-codes.md` 为准。图中 `TX(…)` 表示同一 PG 事务（`TenantTx::run`）内完成的写入。编号 SEQ-xx 供测试用例（`testing/strategy.md`）引用。
> Mermaid 书写约定（保证 mermaid-cli 可渲染）：消息文本不用 `;`、`#`、`{}`；路径参数写作 `:app`、`:ver`；每个 `alt` / `opt` / `loop` 以 `end` 闭合；CI 用 `mmdc` 逐图渲染校验（`01-review` §7）。

| 编号 | 流程 | 服务文档 |
|---|---|---|
| SEQ-01 | 包上传与校验（含上传中断、包非法） | `services/mp-miniapp.md` §6–§8 |
| SEQ-02 | 提审 → 租户审核 → 平台抽审 → 通过 | `services/mp-review.md` |
| SEQ-03 | 灰度发布 → 放量 → 全量 | `services/mp-release.md` §7–§8 |
| SEQ-04 | 回滚 | `services/mp-release.md` §9 |
| SEQ-05 | 清单拉取与分桶（含清单令牌无效、已下架、dimina 过旧） | `services/mp-dist.md` §4、§4.1 |
| SEQ-06 | OAuth 授权 + 同意 + token（含 PKCE 不符、refresh 重用） | `services/mp-auth.md` §5–§7 |
| SEQ-07 | 用户撤销授权链 | `services/mp-auth.md` §10 |
| SEQ-08 | Webhook 投递与重试 | `services/mp-notify.md` §4 |
| SEQ-09 | 设备注册 + 宿主会话签发 + 设备会话 | `services/mp-dist.md` §9–§10、`mp-auth.md` §4 |
| SEQ-10 | 平台强制下架（双人审批）与终端强制执行 | `services/mp-release.md` §10、`mp-server.md` §14.6、`mp-dist.md` §4.2 |
| SEQ-11 | 启动检查与启动票据 | `services/mp-dist.md` §4.2 |

## SEQ-01 包上传与校验

```mermaid
sequenceDiagram
    autonumber
    participant CLI as mp-cli（开发者）
    participant API as mp-server api
    participant S3 as 对象存储
    participant PG as PostgreSQL
    participant W as package_validator worker
    participant N as mp-notify

    CLI->>API: POST /api/v1/dev/apps/:app/versions multipart（version_name, declared_*, package）
    API->>PG: require_app_role(Editor)、miniapp.state、version_name 唯一、套餐上限
    alt Content-Length 超 max_total_pkg_mb
        API-->>CLI: 413 PackageTooLarge 3101
    else 超单请求上限 20 MB
        API-->>CLI: 413 FileTooLarge 1601 use_upload_session=true
    end
    API->>S3: upload_stream packages/:tenant/:app/:version_id.zip（边收边算 sha256、计数）
    alt 客户端断开或空闲 60s 或流中超限
        API->>S3: abort_multipart 或 delete 对象
        API-->>CLI: 409 FileUploadIncomplete 1603 或 413 3101（无任何行写入）
    else 上传完成
        API->>PG: TX(package_artifact 占位、miniapp_version validating、quota reserve、audit)
        API-->>CLI: 200 version_ref, state=validating
    end
    W->>PG: 持租约，SELECT version WHERE state=validating FOR UPDATE SKIP LOCKED
    W->>S3: download_stream 到临时文件
    W->>W: sha256 复核、zip 安全、必需文件、大小、app-config.json、appId 匹配、静态扫描、能力声明
    alt 存在 violation（如缺 main/logic.js 或 eval）
        W->>PG: TX(scan_report fail 与 findings、version.state=invalid)
        W->>N: version.invalid 通知上传者
        CLI->>API: GET /versions/:ver
        API-->>CLI: state=invalid，scan_report.findings（rule=missing、eval_call 等）
    else 通过
        W->>S3: 解压到 web 前缀（Web 宿主用）
        W->>PG: TX(package_artifact 回填、scan_report pass 或 warn、version.state=dev、miniapp draft 到 active)
        W->>N: version.validated 通知上传者
    end
```

## SEQ-02 提审 → 租户审核 → 平台抽审 → 通过

```mermaid
sequenceDiagram
    autonumber
    participant Dev as 开发者
    participant API as mp-server
    participant PG as PostgreSQL
    participant TR as 租户审核员
    participant PR as 平台复核员
    participant N as mp-notify

    Dev->>API: POST /versions/:ver:submit-review（expected_revision）
    API->>PG: TX(锁 miniapp 再锁 version，守卫 state=dev 且无他版在审，resolve_review_mode=tenant_then_platform)
    API->>PG: review(stage=tenant, due_at=now+48h)、version=tenant_review、outbox
    API-->>Dev: 200 tenant_review
    N-->>TR: review.submitted（站内 + 汇总邮件）
    TR->>API: POST /api/v1/tenant/reviews/:id:claim
    alt 审核员即提交人
        API-->>TR: 403 ReviewerConflict 3202
    end
    API->>PG: review pending 到 claimed
    TR->>API: POST /reviews/:id:decide（approve, checklist, expected_revision）
    API->>PG: TX(锁 miniapp、version、review，checklist 必填项校验)
    API->>API: sampled = xxh64(version_id, seed) % 100 小于 platform_sample_ratio(20)
    alt 未抽中
        API->>PG: review approved、version=approved
        N-->>Dev: review.decided approve（邮件 + webhook）
    else 抽中
        API->>PG: review approved、新建 review(stage=platform, sampled=true, due 24h)、version=platform_review
        N-->>PR: review.submitted(platform)
        PR->>API: POST /api/v1/admin/reviews/:id:claim
        PR->>API: POST /reviews/:id:decide（approve）
        API->>PG: TX(review approved、version=approved、approved_at)
        N-->>Dev: review.decided approve（webhook review.decided）
    end
    Note over PG: review_sla worker：due_at 过期则 state=expired 并升级通知，版本状态不变
```

## SEQ-03 灰度发布 → 放量 → 全量

```mermaid
sequenceDiagram
    autonumber
    participant Dev as 开发者 Admin
    participant API as mp-server
    participant PG as PostgreSQL
    participant S3 as 对象存储
    participant R as Redis
    participant OB as outbox（search、analytics、webhook）

    Dev->>API: POST /apps/:app/releases（version_ref, ratio=10, expected_revision）
    API->>PG: TX 开始，SELECT miniapp FOR UPDATE
    API->>S3: HEAD 包对象（package_integrity）
    API->>API: 门禁 version_approved、host_binding、listing_allowed、tenant_active、capabilities_approved、min_dimina、quota
    alt 任一门禁失败
        API-->>Dev: 409 ReleaseGateFailed 3300 details.gates（无宿主绑定时 3003）
    end
    API->>PG: INSERT release(slot=candidate, ratio=10) 铸 version_code=1042、version=gray、release_event(create)
    API->>OB: search upsert、ReleaseCreated、webhook release.published(ratio 10)
    API->>PG: COMMIT
    API->>R: DEL 发布快照 + PUBLISH 失效
    API-->>Dev: 200 release
    Dev->>API: POST /releases/:rel:rollout（ratio=50）
    alt ratio 小于当前
        API-->>Dev: 400 RolloutRatioInvalid 3303
    end
    API->>PG: TX(release.ratio=50、release_event rollout)
    API->>R: 失效快照
    Dev->>API: POST /releases/:rel:rollout（ratio=100）
    API->>PG: TX(旧 stable 及其版本 superseded、candidate 改为 stable 沿用 1042、version gray 到 online、listing 首次 listed、release_event full)
    API->>OB: webhook release.published(ratio 100)、search upsert
    API->>R: 失效快照
```

## SEQ-04 回滚

```mermaid
sequenceDiagram
    autonumber
    participant Dev as 开发者 Admin
    participant API as mp-server
    participant PG as PostgreSQL
    participant R as Redis
    participant Host as 宿主 dimina

    Note over PG: 现状 stable=v1.2(1040)，candidate=v1.3(1042, ratio 30)
    Dev->>API: POST /apps/:app/releases:rollback（空 body）
    API->>PG: TX 锁 miniapp，目标=当前 stable 的版本 v1.2
    alt 无可回滚目标
        API-->>Dev: 409 ReleaseGateFailed gates=rollback_target
    end
    API->>API: 门禁子集 package_integrity、listing_allowed、tenant_active
    API->>PG: candidate(1042) 与 v1.3 置 rolled_back、旧 stable(1040) 置 superseded
    API->>PG: INSERT release(stable, v1.2, rolled_back_from) 铸新号 1043、v1.2 置 online、release_event(rollback)
    API->>PG: outbox webhook release.rolled_back、search、analytics
    API->>R: 失效快照
    API-->>Dev: 200 version_code=1043
    Host->>API: GET manifest（曾命中 candidate 的设备，本地 1042）
    API-->>Host: versionCode 1043（v1.2 包）
    Host->>Host: 1043 大于 1042，下载覆盖，完成回退
```

## SEQ-05 清单拉取与分桶

```mermaid
sequenceDiagram
    autonumber
    participant D as dimina（宿主内）
    participant API as mp-server dist
    participant R as Redis
    participant PG as PostgreSQL
    participant CDN as CDN

    D->>API: GET /v1/dist/apps/:appId/manifest?mt=mpmt_xxx&lang（原样 URL，可能附带不校验的 ts 与 sign）
    API->>R: mp:mt:hash 缓存（miss 时查 PG manifest_token）
    alt 令牌不存在、过期或已吊销
        API-->>D: 401 ManifestTokenInvalid 3404（dimina 保持本地包）
    else 超出每令牌 60 rpm 或每 IP 限额
        API-->>D: 429 RateLimited 1005
    end
    API->>R: 发布快照 moka、Redis、PG
    alt 租户 suspended 或 listing 为 delisted、tenant_offline、platform_offline
        API-->>D: 404 MiniAppDelisted 3301（no-store）
    else 小程序 suspended
        API-->>D: 403 MiniAppSuspended 3001
    else 宿主未绑定
        API-->>D: 404 NotInRollout 3302 reason=host_not_bound
    end
    API->>API: b = xxh64(device_hash 与 miniapp_id) % 100，b 小于 candidate.ratio 选 candidate 否则 stable
    alt 所选版本 minDimina 高于设备上报版本且无可回落 stable
        API-->>D: 404 NotInRollout 3302 reason=dimina_too_old
    end
    API->>API: CdnSigner.sign(storage_key, 600s)，Web 设备另签 webBaseUrl，按 lang 取名称
    API-->>D: 200 data(appId, versionCode, packageUrl, sha256, size, capabilities, scopes) no-store
    D->>CDN: GET packageUrl（签名 10 分钟有效）
    CDN-->>D: zip
    D->>D: 校验 sha256，versionCode 更高才覆盖
    Note over D,API: 所有失败均为非 2xx 加信封，dimina 遇失败继续运行本地包，下架的强制执行见 SEQ-11
```

## SEQ-06 OAuth 授权 + 同意 + token

```mermaid
sequenceDiagram
    autonumber
    participant JS as 小程序 JS
    participant SDK as mp-sdk（宿主内）
    participant U as 用户
    participant AS as mp-server 授权中心
    participant DS as 开发者服务器

    JS->>SDK: mp.auth.authorize(scope=openid profile file.write offline_access)
    SDK->>SDK: 生成 verifier 与 challenge=S256(verifier)
    SDK->>AS: POST /oauth2/authorize（Device mpdv_，client_id=appId, scope, code_challenge, S256）
    AS->>AS: need = requested 减 granted 减 silent（openid 静默）再并 reconfirm
    AS-->>SDK: consent_required（scopes, app, consent_ref）
    SDK->>U: 原生同意页
    U-->>SDK: 同意 profile、file.write、offline_access
    SDK->>AS: POST /oauth2/authorize:consent（consent_ref, granted_scopes, decision=approve）
    AS->>AS: GETDEL consent_ref，TX(consent upsert、authorization_code mpac_ 60s)，webhook user.authorized
    AS-->>SDK: status=code、code、expires_in=60、granted_scopes
    SDK-->>JS: code 与 codeVerifier（SDK 留副本 60s）
    JS->>DS: 业务请求携带 code 与 codeVerifier
    DS->>AS: POST /oauth2/token grant=authorization_code（Basic client_secret）
    AS->>AS: SELECT code FOR UPDATE，校验 client、未过期、未使用
    alt code 已被使用（重放）
        AS->>AS: 吊销该 code 产生的 refresh 族与 access token
        AS-->>DS: 400 invalid_grant 3411
    else base64url(sha256(verifier)) 不等于 challenge
        AS->>AS: code 作废（consumed）
        AS-->>DS: 400 invalid_grant 3411 reason=pkce_mismatch
    else 通过
        AS-->>DS: access_token mpat_、refresh_token mprt_（含 offline_access 才有）、id_token RS256、expires_in 900
    end
    Note over DS,AS: 刷新
    DS->>AS: POST /oauth2/token grant=refresh_token（generation n）
    AS-->>DS: 新 mprt_（n+1）与新 mpat_，旧 token used_at=now
    DS->>AS: 再次使用 generation n 的旧 refresh（被窃或并发）
    AS->>AS: 重用检测，整族 revoked(reuse)，族内 access token 全部吊销并删缓存
    AS-->>DS: 401 OAuthRefreshReuse 3415
    AS->>DS: webhook authorization.revoked reason=refresh_reuse
```

## SEQ-07 用户撤销授权链

```mermaid
sequenceDiagram
    autonumber
    participant U as 用户（我的授权页）
    participant SDK as mp-sdk 或账户 H5
    participant API as mp-server
    participant PG as PostgreSQL
    participant R as Redis
    participant N as mp-notify
    participant DS as 开发者服务器

    U->>SDK: 撤销对小程序 A 的授权
    SDK->>API: DELETE /v1/open/authorizations/:id（用户 token）
    API->>PG: TX(consent.revoked_at=now, revoked_by=user)
    API->>PG: refresh_family（client 属于 A、A.sandbox、A.sdk）state=revoked reason=user_revoked
    API->>PG: access_token 同族与该用户该小程序无族 token revoked_at=now
    API->>PG: webhook_delivery authorization.revoked（openid, reason=user_revoked）
    API->>R: DEL mp:at:hash（逐个）
    API-->>SDK: 200
    N->>DS: POST webhook authorization.revoked（签名）
    DS->>API: POST /oauth2/introspect（token）
    API-->>DS: active=false
    DS->>API: GET /v1/open/users/me（旧 token）
    API-->>DS: 401 OAuthTokenRevoked 3414
    Note over API: 其他原因同一链路：用户封禁或删除 R2、小程序挂起 R3、设备吊销 R4、宿主会话吊销 R5、租户禁用 scope R6、租户封禁 R7、宿主 App 封禁 R8（R3、R6、R7、R8 由 oauth_revocation worker 分批）
```

## SEQ-08 Webhook 投递与重试

```mermaid
sequenceDiagram
    autonumber
    participant Biz as 业务事务（任一域）
    participant PG as webhook_delivery
    participant W as webhook_deliverer worker
    participant DS as 开发者服务器
    participant Con as 开发者控制台

    Biz->>PG: TX 内 INSERT（event_id, event, payload, state=pending, next_attempt_at=now）
    W->>PG: 持租约，SELECT pending 且 next_attempt_at 已到 FOR UPDATE SKIP LOCKED
    W->>W: 解析 URL，拒绝私网与元数据地址，签名 X-MP-Signature t=ts,v1=HMAC(secret, ts.body)
    W->>DS: POST（10s 超时，不跟随重定向）
    alt 2xx
        W->>PG: state=delivered，webhook_consecutive_failures=0
    else 5xx、超时、连接错误
        W->>PG: attempts+1，webhook_consecutive_failures+1，next_attempt_at 按 1m、5m、30m、2h、12h、24h（抖动 10%）
        Note over W,DS: 第 6 次仍失败则 state=failed
    end
    opt 连续失败尝试达到 50 次
        W->>PG: webhook_disabled_at=now，该 client 所有 pending 置 disabled
        W->>W: notify 组织 Admin webhook.disabled
    end
    Note over DS: 接收方按 X-MP-Event-Id 幂等，校验 t 在 300s 内
    Con->>PG: POST /webhook-deliveries/:id:redeliver（经 API）原行 state=pending、attempts=0，沿用 event_id
```

## SEQ-09 设备注册 + 宿主会话签发 + 设备会话

```mermaid
sequenceDiagram
    autonumber
    participant HS as 宿主服务端
    participant HA as 宿主 App
    participant SDK as mp-sdk
    participant API as mp-server（dist 与 oauth）
    participant PG as PostgreSQL

    SDK->>API: POST /v1/dist/device:register（device, public_key Ed25519, platform, sdk，Host 头签名）
    API->>PG: device_hash=HMAC(tenant_key, dev 前缀与 device)，upsert device_key（公钥变化则原地换公钥并按 R4 吊销令牌）
    API->>PG: INSERT manifest_token（mpmt_ hash, 30 天）
    API-->>SDK: device_key_ref、manifest_token、manifest_token_expires_at
    SDK->>SDK: 拼 updateManifestUrl ?mt=mpmt_xxx 交给 dimina
    HA->>HS: 用户已在宿主登录，请求 host token
    HS->>API: POST /v1/dist/host-sessions:issue（host_user_id, profile，X-Host-Key、Ts、Sign）
    alt host_app.user_source = native
        API-->>HS: 403 PermissionDenied reason=user_source_native
    else mp_user banned 或 deleted
        API-->>HS: 403 UserDisabled 1200
    end
    API->>PG: TX(upsert mp_user source=host、host_session mphu_ hash 7d)
    API-->>HS: host_user_token、expires_at
    HS-->>HA: host_user_token
    HA->>SDK: hostUserTokenProvider 返回 token
    SDK->>API: POST /oauth2/device:challenge（device, public_key_ref，Host 头签名）
    API-->>SDK: challenge, expires_in=60
    SDK->>API: POST /oauth2/device:session（device_key_ref, challenge, Ed25519 签名, host_user_token）
    API->>PG: 验签与 challenge 一次性，校验 host_session，用户其他设备数小于 max_devices_per_user
    alt 设备数超限
        API-->>SDK: 403 DeviceLimitExceeded 1206
    end
    API->>PG: device_key.user_id=user，device_session(mpdv_ hash, 24h, host_session_id)
    API-->>SDK: device_session mpdv_、expires_in、user_ref
    Note over SDK,API: 清单令牌到期前 7 天 SDK 调 POST /v1/dist/manifest-token:rotate（Host 签名加设备签名），新旧并存 7 天
    Note over HS,API: 宿主退出登录调 host-sessions:revoke，host_session 删除、device_key.user_id 清空、refresh 族吊销（R5），consent 保留
```

## SEQ-10 平台强制下架（双人审批）与终端强制执行

```mermaid
sequenceDiagram
    autonumber
    participant A as PlatformAdmin 甲
    participant B as PlatformAdmin 乙
    participant API as mp-server admin
    participant PG as PostgreSQL
    participant R as Redis
    participant N as mp-notify
    participant SDK as 宿主 mp-sdk
    participant D as dimina

    A->>API: POST /api/v1/admin/apps/:app:force-offline（reason，X-Tenant-Id 可选）
    API->>PG: TX(approval action=app.force_offline, payload, requested_by=甲, expires_at=now+24h、audit)
    API-->>A: 202 SecondApprovalRequired 3902 approval_id
    N-->>B: approval.requested
    A->>API: POST /api/v1/admin/approvals/:id:approve（甲本人）
    API-->>A: 403 PermissionDenied（approved_by 不得等于 requested_by，ck_two_person）
    B->>API: POST /api/v1/admin/approvals/:id:approve（含 MFA step-up）
    API->>PG: TX(approval approved_by=乙，执行：锁 miniapp，listing=platform_offline、listing_reason，活动版本置 offline，release_event force_offline，approval=executed)
    API->>PG: outbox webhook app.listing_changed、search upsert、notify 组织 Owner 与 TenantAdmin
    API->>R: 失效发布快照
    API-->>B: 200
    SDK->>API: POST /v1/dist/launch:check（app_id, device_key_ref，Host 签名）
    API-->>SDK: allowed=false, reason=delisted, action=uninstall
    SDK->>D: 拒绝启动并调用 uninstallMiniProgram
    D->>API: GET manifest（其他已缓存 URL 的设备）
    API-->>D: 404 MiniAppDelisted 3301（dimina 不更新，启动仍被 launch.check 拦截）
    Note over API: 审批 24h 未处理则 expired，动作不执行。PlatformSecurity 发起时无需第二审批（state-machines §3）。租户 restore 无权解除 platform_offline
```

## SEQ-11 启动检查与启动票据

```mermaid
sequenceDiagram
    autonumber
    participant User as 用户
    participant SDK as 宿主 mp-sdk
    participant API as mp-server dist
    participant R as Redis
    participant D as dimina
    participant JS as 小程序 JS 壳

    User->>SDK: 点击打开小程序 A
    SDK->>API: POST /v1/dist/launch:check（app_id, device_key_ref, installed_version_code，X-Dimina-Version，Host 签名）
    alt 网络不可用
        SDK->>SDK: 使用 24h 内缓存结果，缓存的 allowed=false 永不过期
    else 在线
        API->>R: 读发布快照，记录设备 dimina 版本
        alt 租户或小程序 suspended
            API-->>SDK: allowed=false, reason=suspended, action=keep
        else 平台或租户强制下架、已删除
            API-->>SDK: allowed=false, reason=delisted, action=uninstall
        else 开发者下架或未上架
            API-->>SDK: allowed=false, reason=delisted, action=keep
        else 宿主未绑定
            API-->>SDK: allowed=false, reason=host_not_bound, action=keep
        else dimina 低于所选版本 minDimina
            API-->>SDK: allowed=false, reason=dimina_too_old, action=keep
        else 允许
            API->>API: INSERT launch_ticket(mplt_ hash, miniapp, device, 24h)
            API-->>SDK: allowed=true, launch_ticket=mplt_xxx, ticket_expires_at
        end
    end
    alt allowed=false
        SDK-->>User: 提示不可用，action=uninstall 时调 dimina uninstallMiniProgram
    else allowed=true
        SDK->>D: 启动，启动 query __mpt=mplt_xxx
        D->>JS: getLaunchOptionsSync().query 含 __mpt
        JS->>SDK: extBridge 调用，data 携带 __mpt
        SDK->>SDK: 本地票据表反查 appId，拒绝未知或过期票据
    end
```
