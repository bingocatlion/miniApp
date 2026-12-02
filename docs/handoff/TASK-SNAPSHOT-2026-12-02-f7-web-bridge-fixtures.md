# F7 9.3 Web 桥接夹具

使用现有 WASM、小程序编译包和 Chrome 158，本机回归 5 项通过。主机切片仍跑 81 个目录事件，另用 IM 切片在实际 Dimina Worker 调用四个组事件。每个事件都核对有效票据的 9012、错配票据的 1302，以及完整结构化错误体。BR-10 继续验证 3801、一次 9015 和重订阅恢复。 [Chrome 回执](../gates/evidence/f7-local-web-bridge-groups-3f76a6d9/receipt.json)

9.3 已完成本机验收。Chrome 158、真实 Dimina Worker、运行中的 Auth 路由、PG17 和 Redis 核对 9003、3412、授权码签发和 PKCE 兑换。 [浏览器回执](../gates/evidence/f7-local-web-developer-authorization/receipt.json)

同意端点的契约已同步到 Rust、TypeScript 与 OpenAPI。批准带实际授权范围，拒绝仅带状态。同意引用已归为日志 D 类。290 项 Rust 与 53 项 Node 契约测试通过。运行路由、开发者授权码兑换和宿主同意界面仍待接入。 [契约 ADR](../adr/0010-oauth-consent-response.md) · [回归记录](../bugfix/BugFix-20261202-oauth-consent-contract.md)

Redis 原子比较删除已通过本机 Redis 验证，并接入设备挑战。Auth 完整类型检查触发磁盘保护线，设备挑战 HTTP 回归待验。这一阶段还发现设备会话缺少 sandbox 策略所需的 Host Key 签发环境。 [缓存回归](../bugfix/BugFix-20261202-oauth-bound-cache-consumption.md)

0057 已为设备会话添加签发环境，签发入口写入已验签 Host Key 的环境。PG17 验证了生产、sandbox、存量空值、无效值拒绝与迁移往返。Rust 全量 Auth 类型检查触发磁盘保护线，签发与挑战的 HTTP 回归待运行。开发者授权仍需读取该字段并执行 sandbox 策略，之后验收同意、兑换及真实 Worker 回传。 [回归记录](../bugfix/BugFix-20261202-device-session-host-key-environment.md)

开发者授权入口已接入签发环境、登记客户端、回调与 scope 判定，以及 Redis 同意记录。`mp-miniapp` 和 Auth 类型检查、九组 PG17 查询以及 13 项本机 HTTP 和仓库合同通过。补齐了此前的设备挑战及签发 HTTP 回归。待接入同意决策、真实兑换及宿主 Worker 回归。 [授权入口回归](../bugfix/BugFix-20261202-developer-oauth-authorize.md)

`POST /oauth2/authorize:consent` 已接通绑定设备的拒绝与部分批准。拒绝无数据库写入。批准复查实时授权条件，将持久同意、授权码和 `ConsentGranted` 分析事件写入一个租户事务。首次授权 webhook、机密客户端兑换及宿主 Worker 验收继续跟踪。 [同意回归](../bugfix/BugFix-20261202-developer-oauth-consent.md)

首次授权已按订阅在同一租户事务写入 `user.authorized`，持久配对 OpenID 和实际授权范围随事件入队。重复批准无重复事件，outbox 失败会回滚业务写入。机密客户端兑换及宿主 Worker 验收继续跟踪。 [首次授权回归](../bugfix/BugFix-20261202-developer-authorization-webhook.md)

机密客户端授权码已通过现有 `/oauth2/token` 支持 Basic 和表单密钥认证。当前覆盖不含 `openid` 的授权码及其可选首代刷新族。还需接入 RS256 `id_token`、机密客户端刷新和真实 Worker 的 9003、3412 验收。 [兑换回归](../bugfix/BugFix-20261202-developer-oauth-code-exchange.md)

机密客户端刷新已支持范围缩小、存量首代轮换和旧令牌重用撤销。0058 持久化当前范围，回滚不会恢复已缩小的授权。RS256 `id_token` 及真实 Worker 的 9003、3412 验收继续跟踪。 [刷新回归](../bugfix/BugFix-20261202-developer-oauth-refresh.md)

开发者授权码与刷新已支持 RS256 `id_token`。本机合同用真实 RSA 签名与 issuer 公布的公钥验签，覆盖配对身份、登录时间、nonce、访问令牌绑定和签名失败重试。真实 Worker 的 9003、3412 端到端验收继续跟踪。 [身份令牌回归](../bugfix/BugFix-20261202-developer-oidc-id-token.md)

Web 宿主已接入受信同意弹层，真实 Worker 的用户拒绝、Auth 拒绝非法 scope 及成功授权可完整回传。服务端数据库只记录批准后的一次授权码和关联访问令牌。 [桥接回归](../bugfix/BugFix-20261202-web-developer-authorize.md)
