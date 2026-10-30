# Spec Delta

## Purpose

定义平台为终端设备签发、可校验、可吊销的设备证书，供 P2P 直连双方在不经服务端中转的情况下相互认证对端设备、用户与所属租户宿主。

## ADDED Requirements

### Requirement: 证书签发前提
平台 SHALL 只为同时满足以下条件的设备签发证书：持有有效设备会话、设备 `state=active`、设备已绑定 `state=active` 的终端用户、所属宿主 App 与租户均为 active；任一条件不满足 MUST 拒绝签发（设备会话无效返回 `OAuthTokenRevoked` 3414，未绑定用户或用户被封禁返回 `PermissionDenied` 1103）。

#### Scenario: 未绑定用户的设备
- **WHEN** 设备会话有效但设备未绑定用户时申请证书
- **THEN** 拒绝签发，返回 `code=1103`

#### Scenario: 设备会话已吊销
- **WHEN** 以已吊销的设备会话申请证书
- **THEN** 返回 `code=3414`

### Requirement: 租户禁用 p2p 时不签发
租户在 `disabled_scopes` 中禁用 `p2p` 时，平台 SHALL 拒绝为该租户任何设备签发证书，返回 `PermissionDenied`（1103，`details.reason = "p2p_disabled"`）。

#### Scenario: 租户禁用 p2p
- **WHEN** 租户把 `p2p` 加入 `disabled_scopes` 后其设备申请证书
- **THEN** 返回 `code=1103` 且 `details.reason="p2p_disabled"`

### Requirement: 证书内容与有效期
证书 SHALL 包含版本号、序列号（随机 16 字节）、`tenant_ref`、`host_ref`、`device_key_ref`、`user_ref`、设备 Ed25519 公钥、`not_before`、`not_after` 与签发密钥 `kid`；`not_after` MUST 不晚于签发时刻 + 24 小时，且不晚于所依据设备会话的过期时刻。证书 MUST NOT 含宿主原始用户 id、手机号或邮箱。

#### Scenario: 设备会话剩余 2 小时
- **WHEN** 设备会话将在 2 小时后过期时申请证书
- **THEN** 证书 `not_after` 不晚于该设备会话的过期时刻

#### Scenario: 内容不含 PII
- **WHEN** 已登记手机号的用户设备获得证书并解码
- **THEN** 证书字段中不出现该手机号或 `host_user_id`

### Requirement: 平台签名与验证密钥发布
证书 SHALL 由平台持有、私钥不出 KMS 的 Ed25519 密钥签名；验证公钥按 `kid` 发布给 SDK 与 IM 服务端；签名密钥轮换后旧 `kid` 的公钥 MUST 至少再保留 24 小时，使已签发证书在有效期内仍可校验。

#### Scenario: 轮换后旧证书
- **WHEN** 签名密钥轮换后 12 小时校验轮换前签发且未过期的证书
- **THEN** 以旧 `kid` 公钥校验通过

### Requirement: 离线校验规则
校验方 SHALL 依次检查：签名可由对应 `kid` 公钥验证；当前时间在 `[not_before − 60s, not_after]` 内；证书 `tenant_ref` 与 `host_ref` 等于校验方自身证书的对应值；对端在握手中证明持有证书中公钥对应的私钥。任一不满足 MUST 拒绝连接。

#### Scenario: 跨宿主直连
- **WHEN** 宿主 H1 的设备与宿主 H2 的设备（同一租户）尝试直连并交换证书
- **THEN** 双方校验均失败，连接被拒绝

#### Scenario: 篡改证书
- **WHEN** 证书中的 `user_ref` 被修改 1 个字符
- **THEN** 签名校验失败

#### Scenario: 冒用他人证书
- **WHEN** 攻击者重放他人证书但无法用证书公钥对握手挑战签名
- **THEN** 连接被拒绝

### Requirement: 证书在线状态与吊销
平台 SHALL 提供按证书序列号与 `device_key_ref` 查询证书状态的服务端能力，在设备被吊销、设备换公钥、设备解绑或换绑用户、用户被封禁 / 删除、宿主 App 或租户被封禁后 5 秒内返回 `revoked`；直连信令经平台转发时 MUST 先查询双方证书状态，`revoked` 时拒绝转发信令。

#### Scenario: 设备吊销后的信令
- **WHEN** 设备 D 被吊销后 5 秒，D 以吊销前签发且未过期的证书发起直连信令
- **THEN** 状态查询返回 `revoked`，信令被拒绝

#### Scenario: 宿主退出登录
- **WHEN** 宿主对用户 U 调用 `dist.host_sessions.revoke`
- **THEN** U 的设备此前获得的证书状态在 5 秒内变为 `revoked`

#### Scenario: 正常状态
- **WHEN** 设备、用户、宿主、租户均有效时查询证书状态
- **THEN** 返回 `valid`

### Requirement: 证书签发审计与指标
证书签发 SHALL NOT 写 `audit_log`（高频），而是计数 `mp_device_cert_issued_total{result}`；状态查询结果为 `revoked` 时计数 `mp_device_cert_revoked_hits_total`。

#### Scenario: 签发计数
- **WHEN** 成功签发 3 张证书、拒绝 1 次
- **THEN** `mp_device_cert_issued_total{result="ok"}` 增加 3，`{result="denied"}` 增加 1，`audit_log` 无新增行
