# F6 授权列表服务端验收

Auth 新增 `GET /v1/open/authorizations`，当前签发域的 `.sdk` 用户 Bearer 才能读取授权。`view=app` 仅返回当前小程序授权。默认的 `view=account` 用于受信宿主的「我的授权」，返回该账号在本租户的有效授权。列表带 `Cache-Control: no-store`，按授权时间及 ID 倒序分页。 [接口设计](../detailed-design/services/mp-auth.md#14-userinfo-与开放-api-鉴权)

修复前列表返回 404。修复后，隔离 Docker PostgreSQL 17.12 的 14 项 Auth 合同通过。新用例以设备会话完成 S256 授权码兑换，核对应用视图、账号分页、同租户其他用户隔离、已撤销记录排除、跨视图游标 1004、开发者 Bearer 1103。现有 UserInfo 和令牌回归同时通过。

F6 进度仍为 **48/73**。7.2 的原生授权列表接口、R1 主动撤销、Store 云同步和旧 `AuthManager` 迁移继续跟踪。
