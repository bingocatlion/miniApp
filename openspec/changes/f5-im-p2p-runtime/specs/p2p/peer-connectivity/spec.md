# Spec Delta

## Purpose

定义基座版 F 中 P2P 的服务端与端到端行为：以平台设备证书认证的对等端注册与发现范围、经 IM 协议服务的信令、双向证书认证的加密直连，以及离线邮箱的存储、配额与同步。

## ADDED Requirements

### Requirement: 对等端注册必须出示有效设备证书
已认证 IM 连接调用 `p2p.peerRegister` 时 MUST 附带平台签发的设备证书（f3 `identity/device-certificate`）及设备私钥对 `endpoint_id` 的签名；服务端 SHALL 校验证书签名与有效期、证书在线状态为 `valid`、证书 `device_key_ref` / `user_ref` 与连接身份一致、签名可由证书中的设备公钥验证，任何一项不符返回 `PERMISSION_DENIED` 且不写入。

#### Scenario: 有效证书注册成功
- **WHEN** 用户 A 的设备以有效证书和对 `endpoint_id` 的有效签名注册
- **THEN** 注册成功，`p2p.peerList` 中出现该设备

#### Scenario: 端点绑定签名无效
- **WHEN** 对 `endpoint_id` 的签名不能由证书中的设备公钥验证
- **THEN** 返回 `PERMISSION_DENIED`（2），不产生对等端记录

#### Scenario: 冒用他人证书
- **WHEN** 用户 B 的连接出示用户 A 设备的证书
- **THEN** 返回 `PERMISSION_DENIED`（2）

### Requirement: 对等端记录带过期时间
对等端记录 MUST 满足 `expires_at > updated_at`；过期记录 SHALL 不再出现在 `p2p.peerList` 与 `p2p.peerGetEndpoint` 结果中；`p2p.peerUnregister` SHALL 立即移除本设备记录。

#### Scenario: 过期记录不可见
- **WHEN** 对等端记录到达 `expires_at` 后查询 `p2p.peerList`
- **THEN** 结果不含该设备

#### Scenario: 非法有效期
- **WHEN** 注册请求的 `expires_at` 小于等于 `updated_at`
- **THEN** 返回 `VALIDATION_FAILED`（4）

### Requirement: 发现范围限于同租户同宿主 App
`p2p.peerList` 与 `p2p.peerGetEndpoint` SHALL 只返回与调用方同租户、同宿主 App（同 `im_app_id`）的对等端，并标注 `same_user`；租户在 `auth_policy.disabled_scopes` 中禁用 `p2p` 时，注册与发现 MUST 返回 `PERMISSION_DENIED`。

#### Scenario: 其他宿主 App 的设备不可见
- **WHEN** 宿主 App H1 的用户查询对等端，而 H2 的设备已注册
- **THEN** 结果不含 H2 的设备

#### Scenario: 标注同一用户
- **WHEN** 用户 A 的手机查询对等端，A 的平板与用户 B 的手机均已注册
- **THEN** A 的平板 `same_user=true`，B 的手机 `same_user=false`

#### Scenario: 租户禁用 p2p
- **WHEN** 租户禁用 `p2p` 后调用 `p2p.peerRegister`
- **THEN** 返回 `PERMISSION_DENIED`（2）

### Requirement: 信令经 IM 协议服务转发
直连建立所需的信令（`p2p.callRequest`、`p2p.callAccept`、`p2p.callReject`、`p2p.callHangup`、`p2p.callSendSignal`）SHALL 经已认证的 IM 协议连接转发给目标设备，转发前 MUST 查询双方证书状态，任一为 `revoked` 则拒绝；单条信令有效期 60 秒，会话状态保留 24 小时；目标离线时信令进入邮箱。

#### Scenario: 在线信令转发
- **WHEN** A 向在线的 B 发起 `p2p.callRequest`
- **THEN** B 的 IM 连接收到该信令，`p2p.callGetState` 返回 `ringing`

#### Scenario: 拒绝后状态终止
- **WHEN** B 调用 `p2p.callReject`
- **THEN** A 收到拒绝信令，状态为 `rejected`

#### Scenario: 吊销设备的信令被拒
- **WHEN** 设备证书状态为 `revoked` 的设备发起 `p2p.callRequest`
- **THEN** 返回 `PERMISSION_DENIED`（2），目标不收到信令

#### Scenario: 过期信令不投递
- **WHEN** 信令创建 60 秒后才被目标拉取
- **THEN** 该信令不再投递

### Requirement: ICE 服务器配置下发不泄漏 TURN 凭据
`p2p.callGetIceServers` SHALL 返回配置的 STUN / TURN 地址，以及由 TTL（默认 600 秒）算出的 Unix 毫秒时间戳 `expires_at`。未配置 TURN 地址时 MUST 返回空的 TURN 用户名与凭据。

#### Scenario: 未配置 TURN
- **WHEN** `P2P_CALL_TURN_URLS` 为空而 `P2P_CALL_TURN_CREDENTIAL` 有值
- **THEN** 响应中 `turn_urls` 为空，`turn_username` 与 `turn_credential` 为空字符串

### Requirement: 直连双方相互校验设备证书
建立直连时双方 SHALL 在传输连接上交换设备证书并按 f3 离线校验规则各自校验：签名可由对应 `kid` 公钥验证、在有效期内、`tenant_ref` 与 `host_ref` 与本端一致、对端用证书公钥对本次握手挑战签名有效。任一校验失败 MUST 中止连接，不传输任何业务数据。

#### Scenario: 双向认证成功
- **WHEN** 同一宿主 App 的 A 与 B 均持有效证书并发起直连
- **THEN** 连接建立，双方各自记录对端的 `device_key` 引用

#### Scenario: 对端无法证明持有私钥
- **WHEN** 对端重放 B 的证书但不能用其公钥对挑战签名
- **THEN** A 中止连接，未发送任何业务载荷

### Requirement: 直连传输必须加密
直连 SHALL 使用带前向保密的认证加密传输（QUIC / TLS 1.3），MUST NOT 降级为明文；中继转发时中继方 MUST 无法读取载荷。消息级 E2EE（`encryption_mode`）在 F 中仅预留，不实现。

#### Scenario: 经中继时载荷不可读
- **WHEN** 双方无法打洞而经中继建立连接并传输载荷 "ping"
- **THEN** 中继侧抓包中不出现明文 "ping"

### Requirement: 离线邮箱存储受配额约束
目标设备不可直连时，发送方 SHALL 以 `p2p.mailboxPutBatch` 写入加密载荷；服务端 MUST 校验单条大小与每账号、每设备总量（默认每账号 100 MiB），超限整批拒绝；条目到期后由清理任务删除。

#### Scenario: 超出账号配额
- **WHEN** 写入后目标账号邮箱总量将超过 100 MiB
- **THEN** 整批拒绝并返回配额错误，已有条目不变

#### Scenario: 过期条目清理
- **WHEN** 条目 `expires_at` 已过且清理任务运行
- **THEN** 该条目被删除，`p2p.mailboxGetState` 的 `item_count` 相应减少

### Requirement: 邮箱同步至少一次且确认后删除
目标设备 SHALL 以 `p2p.mailboxPull` 拉取本设备条目（默认 100 条、上限 500 条），处理后以 `p2p.mailboxAckDelete` 确认删除；未确认的条目 MUST 在下次拉取时再次返回。设备只能拉取发给自己的条目。

#### Scenario: 未确认重投
- **WHEN** B 拉取 3 条但只确认 2 条
- **THEN** 下次拉取只返回未确认的 1 条

#### Scenario: 拉取上限
- **WHEN** 请求 `limit=1000`
- **THEN** 最多返回 500 条

#### Scenario: 不能拉取他人条目
- **WHEN** A 以 B 的 `target_device_id` 调用 `p2p.mailboxPull`
- **THEN** 返回 `PERMISSION_DENIED`（2）

### Requirement: 证书吊销使对等端失效
设备证书或设备密钥被吊销时，系统 SHALL 在 60 秒内删除其对等端记录并向同宿主 App 的在线设备推送对等端失效事件；该设备此后的注册与邮箱写入 MUST 被拒。

#### Scenario: 吊销后从发现结果消失
- **WHEN** A 的设备证书被吊销
- **THEN** 60 秒内 B 的 `p2p.peerList` 不再包含 A 的该设备，B 收到对等端失效事件

### Requirement: P2P 数据按租户隔离
P2P 对等端、信令状态与邮箱表 MUST 带 `tenant_id` 并受 RLS 约束：未设置租户时返回 0 行，跨租户查询返回 0 行。

#### Scenario: 未设租户读取邮箱
- **WHEN** 未设置 `ab.tenant_id` 直接查询邮箱表
- **THEN** 返回 0 行
