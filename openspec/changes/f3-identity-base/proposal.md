# Proposal

## Why

SDK、分发面、IM 与 P2P 都依赖同一套平台身份。基座阶段 IM 与 P2P 要运行态可用，若先用上游 IM 自有账号跑通，MVP3 接入授权中心时就要整体替换身份，造成返工。因此身份底层件必须在 F 一次做成最终形态；OAuth 同意流程等业务部分留到 MVP3。

## What Changes

- 控制台三套认证：audience `mp-dev` / `mp-tenant` / `mp-ops` 的 JWT 与刷新会话（复用 `services/auth.rs`），Casbin 域改为租户 UUID 并迁移旧策略，`orgs[].my_role` 按组织过滤按钮码。
- 宿主 App 凭据：`host_app` / `host_app_key`，HKDF 派生 `sign_key_enc`（KMS 信封），HMAC 验签（时间窗 ±300s、重放缓存），密钥轮换 `active → rotating → revoked`。
- 设备身份：`dist.device.register`、`oauth.device.challenge` / `oauth.device.session`，设备密钥签名挑战，设备会话 `mpdv_`，单用户设备上限（1206）。
- 终端用户映射：`dist.host_sessions.issue` / `revoke`，宿主用户 upsert 为 `mp_user(source=host)`；`tenant_key_enc` 及 `device_hash` / `openid` / `unionid` 的 HMAC 域分隔规则。
- 设备证书：平台签发、可吊销，供 P2P 直连双方认证（f5 使用）。
- 撤销链基础：设备吊销、宿主会话失效、用户封禁时联动吊销会话与 token（`revocation_job`）。
- 分发访问控制（服务端）：`dist.manifest.get`（清单令牌 `mpmt_` 校验、灰度分桶、`no-store`、错误 3404）、`dist.manifest_token.rotate`、`dist.launch.check`（`allowed`、`action`、启动票据 `mplt_`、`app_id` / `path` / `capabilities` / `scopes` / `allowed_domains`）。数据只读 `release` 等表，不含发布写入流程。
- 开发种子工具 `mp-server seed sample-app`：从 dimina 示例包创建租户、宿主 App、小程序、版本与 stable 发布行，供 F 退出演示使用；仅 `RUN_MODE=development|staging` 可用。

泳道与工期：BE2 主导，第 4–10 周（分发访问控制在第 8–10 周）。闸口 G3（第 10 周：身份底层件与分发访问控制过契约测试）。

不在范围：`/oauth2/authorize` 同意流程、scope 管理、开放 API、开发者服务器对接、平台原生账号注册（MVP3）；版本发布、灰度调整、上下架的写入流程（MVP1）。

## Capabilities

### New Capabilities
- `identity/console-auth`：三个控制台账号的登录、刷新、MFA 预留、会话上限与按钮码下发。
- `identity/host-app-credentials`：宿主 App Host Key 的签发、HMAC 验签、轮换与吊销。
- `identity/device-session`：设备注册、挑战签名、设备会话签发与失效、设备上限。
- `identity/end-user-mapping`：宿主用户到平台终端用户的映射，以及 openid、unionid、device_hash 的稳定派生规则。
- `identity/device-certificate`：P2P 设备证书的签发、校验与吊销。
- `distribution/launch-control`：清单访问令牌、清单响应、启动前检查与启动票据的服务端行为。

### Modified Capabilities

（无）

## Impact

- 代码：`crates/mp-identity`、`mp-auth` 的底层部分、`mp-dist`（设备、宿主会话、清单、启动检查）、种子工具。
- 表：`mp_identity.*`、`mp_auth.device_key` / `device_session` / `mp_user` / `openid_mapping` / `unionid_mapping`、`mp_dist.manifest_token` / `launch_ticket`、`tenants.tenant_key_enc`。
- f5（IM / P2P 身份）、f6（SDK 认证）、f7（宿主启动）依赖本 change。
