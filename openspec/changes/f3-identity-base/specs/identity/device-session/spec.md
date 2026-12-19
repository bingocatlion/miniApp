# Spec Delta

## Purpose

定义 SDK 设备注册、设备密钥挑战签名、设备会话 `mpdv_` 的签发与失效、单用户设备上限，以及设备与宿主会话失效时的撤销链基础行为，使终端身份可被 IM、P2P 与授权中心共同使用。

## ADDED Requirements

### Requirement: 设备注册与幂等
`dist.device.register{device, public_key, platform, sdk}`（Host 头签名）SHALL 以 `device_hash = HMAC-SHA256(tenant_key, "dev\0" ‖ device)` 按 `(host_app_id, device_hash)` 查找设备：不存在则新建 `active` 设备；存在且公钥相同则只更新 `platform`、`sdk_version`、`last_seen_at`；原始 `device` 值 MUST NOT 落库。

#### Scenario: 首次注册
- **WHEN** 新设备首次调用 `dist.device.register`
- **THEN** 返回 `device_key_ref`、以 `mpmt_` 开头的 `manifest_token` 与按 `MANIFEST_TOKEN_TTL_DAYS` 计算的 `manifest_token_expires_at`，默认约 30 天后

#### Scenario: 相同公钥重复注册
- **WHEN** 同一设备以相同公钥再次注册
- **THEN** 返回相同的 `device_key_ref`，`device_key` 行数不变，该设备已有设备会话仍然有效

### Requirement: 设备换公钥时原地替换并吊销令牌
同一 `(host_app_id, device_hash)` 以不同公钥注册时，系统 SHALL 原地更新该行的 `public_key`、置 `state=active`、`user_id=NULL`，并对该设备执行撤销原因 R4 的令牌动作：吊销其全部 refresh 族、access token、设备会话与清单令牌。

#### Scenario: 重装后注册
- **WHEN** 设备已绑定用户 U 且持有设备会话 S 与清单令牌 T1，随后以新公钥注册
- **THEN** 返回新清单令牌 T2；S 访问 `oauth.session.me` 返回 `code=3414`；T1 请求清单返回 `code=3404` 且 `details.reason="revoked"`；设备 `user_id` 为空

### Requirement: 设备公钥格式校验
`public_key` SHALL 为 base64url 编码的 32 字节 Ed25519 公钥，`platform` ∈ {`android`, `ios`, `harmony`, `web`}；格式不符返回 `InvalidParams`（1001）且不写库。

#### Scenario: 公钥长度错误
- **WHEN** `public_key` 解码后为 31 字节
- **THEN** 响应 `code=1001`，`details.fields` 含 `public_key`

### Requirement: 设备挑战
`oauth.device.challenge{device_key_ref}`（Host 头签名）SHALL 对属于本宿主且 `active` 的设备返回 `{challenge: base64url(32 字节), expires_in: 60}`；设备不存在、属于其他宿主或已吊销时返回 `HostKeyInvalid`（3400，`details.reason = "device_unknown"`）。

#### Scenario: 其他宿主的设备
- **WHEN** 宿主 H2 的签名请求携带宿主 H1 设备的 `device_key_ref`
- **THEN** 响应 `code=3400` 且 `details.reason="device_unknown"`

### Requirement: 设备会话签发
`oauth.device.session{device_key_ref, challenge, signature, host_user_token?}`（Host 头签名）SHALL 校验 `signature = Ed25519(device_priv, challenge ‖ issuer)` 且挑战未过期、未使用（一次性），通过后签发 `mpdv_` + base64url(32 字节) 设备会话，服务端只存 SHA-256，有效期 24 小时，返回 `{device_session, expires_in: 86400, user_ref?}`；挑战过期、已用或签名不符返回 `OAuthInvalidGrant`（3411，`details.reason ∈ {challenge_invalid, signature_invalid}`）。

#### Scenario: 挑战重用
- **WHEN** 用同一 challenge 与有效签名第二次调用 `oauth.device.session`
- **THEN** 响应 `code=3411` 且 `details.reason="challenge_invalid"`

#### Scenario: 挑战超时
- **WHEN** 获取 challenge 61 秒后提交
- **THEN** 响应 `code=3411`

#### Scenario: 成功签发
- **WHEN** 有效挑战与正确签名提交且未带 `host_user_token`、设备未绑定用户
- **THEN** 返回 `mpdv_` 开头的 `device_session`、`expires_in=86400`，响应不含 `user_ref`

### Requirement: 宿主映射用户绑定
携带 `host_user_token` 时，系统 SHALL 校验其对应的宿主会话属于本宿主且未过期，然后把设备 `user_id` 置为该会话用户，并在设备会话中记录 `host_session_id`；令牌无效或过期返回 `OAuthTokenRevoked`（3414）；未携带时设备会话的用户取设备当前绑定用户（可为空）。

#### Scenario: 绑定成功
- **WHEN** 携带有效 `mphu_` 令牌申请设备会话
- **THEN** 响应 `user_ref` 以 `mp_usr_` 开头且等于该宿主用户映射的终端用户

#### Scenario: 宿主令牌已过期
- **WHEN** 携带 8 天前签发且 ttl 为 7 天的 `host_user_token`
- **THEN** 响应 `code=3414`

### Requirement: 单用户设备上限
绑定用户时，系统 SHALL 统计该用户除本设备外 `state=active` 且已绑定的设备数，≥ 租户套餐 `max_devices_per_user`（默认 10）时返回 `DeviceLimitExceeded`（1206）且不绑定。

#### Scenario: 第 11 台设备
- **WHEN** 用户已绑定 10 台 active 设备，第 11 台设备携带该用户的宿主令牌申请设备会话
- **THEN** 响应 `code=1206`，第 11 台设备 `user_id` 保持为空

#### Scenario: 已绑定设备续期
- **WHEN** 用户已有 10 台设备，其中一台在 24 小时到期后重新申请设备会话
- **THEN** 签发成功（本设备不计入）

### Requirement: 设备会话校验
`Authorization: Device mpdv_…` SHALL 以 SHA-256 查找会话并解析出租户、设备与用户；会话已吊销、已过期、设备 `state=revoked`，或宿主映射用户的宿主会话已失效时 MUST 返回 `OAuthTokenRevoked`（3414）。

#### Scenario: 设备吊销后
- **WHEN** 设备被置为 `revoked` 后用其设备会话调用 `oauth.session.me`
- **THEN** 响应 `code=3414`

#### Scenario: 过期会话
- **WHEN** 签发 24 小时零 1 秒后使用该设备会话
- **THEN** 响应 `code=3414`

### Requirement: 撤销任务记录与执行时限
每次撤销 SHALL 在发起方事务内写 `mp_auth.revocation_job(tenant_id, reason, scope)`：原因 R2（用户封禁 / 删除）、R4（设备吊销）、R5（宿主会话吊销）在同一事务内同步执行并置 `done`；R7（租户封禁）、R8（宿主封禁）由 `oauth_revocation` worker 以每批 1000 族执行；同步原因的令牌 MUST 在 5 秒内对所有实例失效。

#### Scenario: 同步撤销
- **WHEN** 设备 D 被吊销
- **THEN** 同一事务内存在 `reason='device_revoked'`、`state='done'` 的撤销任务，5 秒内 D 的 access token 校验返回 `code=3414`

#### Scenario: 异步撤销批处理
- **WHEN** 拥有 2500 个 refresh 族的宿主被封禁
- **THEN** 撤销任务初始 `state='pending'`，worker 分 3 批处理后置 `done` 并写 `done_at`

#### Scenario: 租户暂停和解封
- **WHEN** 租户暂停触发 R7，然后在原清单令牌有效期内恢复
- **THEN** R7 撤销现有 refresh 族、访问令牌及设备会话，保留清单令牌的撤销状态和到期时间。租户暂停期间清单返回 3301。恢复后，仍有效的原清单令牌可继续使用。

### Requirement: 撤销不被缓存掩盖
令牌与会话的有效性缓存 SHALL 只缓存正结果且 TTL ≤ 60 秒；撤销 MUST 同步删除对应缓存键，撤销结果永不缓存。

#### Scenario: 缓存中的设备会话
- **WHEN** 某设备会话的正结果已被缓存，随后该设备被吊销
- **THEN** 下一次使用该设备会话立即返回 `code=3414`，不等待缓存过期
