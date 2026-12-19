# 开发者 OAuth 授权入口

`POST /oauth2/authorize` 原来只识别派生的 `.sdk` 客户端。此前的签发 SQL 对已登记的开发者客户端也只有 `.sdk` 路径，PG17 回归无法查询到该机密客户端的授权码。

开发者请求复用设备、小程序、宿主和 scope 的权威查询，增加登记客户端、精确 redirect 和 sandbox 签发环境的判定。资格校验与直接发码在同一 SQL 语句中完成。需要交互同意时，服务在共享 Redis 预留有效期为 600 秒的绑定记录。响应携带待同意范围及文案。静默请求需要同意时返回 3413。 [Auth 服务设计](../detailed-design/services/mp-auth.md)

本机 Docker PG17 以 `mp_auth_app` 执行生产查询，九组通过。覆盖生产与 sandbox 签发、生产或存量会话拒绝 sandbox、存量生产授权、精确回调、非法 scope、需要同意和租户隔离。授权码行核对了实际客户端和回调。 `mp-miniapp` 和 Auth 的有 Redis、无 Redis 配置均通过类型检查。开发者与 SDK 授权合同 7 项、设备会话仓库 3 项、签名设备 HTTP 合同 3 项全绿。真实 Redis 回读核对了待同意记录的租户、用户、设备、客户端、scope、PKCE challenge 和 600 秒有效期。

F7 9.3 仍跟踪同意结果的原子消费和签发、机密客户端兑换、宿主同意界面及 Worker 端到端验证。
