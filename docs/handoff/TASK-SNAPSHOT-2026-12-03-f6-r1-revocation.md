# F6 用户主动撤销 OAuth 授权

`DELETE /v1/open/authorizations/{id}` 已接通真实 SDK 用户 Bearer。接口要求有效的 `openid`，按签发域、用户和令牌所属小程序定位授权。默认使用应用视图，跨应用的授权 ID 返回 1002，`view=account` 返回 1103。宿主跨应用撤销需要独立的宿主授权依据。 [Auth 接口设计](../detailed-design/services/mp-auth.md#14-userinfo-与开放-api-鉴权)

撤销事务覆盖当前应用的 SDK、生产和沙箱 OAuth 凭据。它使未兑换的授权码过期，撤销刷新族和用户访问令牌，并写入已完成的撤销任务及订阅方的 webhook。账号行锁让授权签发和撤销串行化。迁移 `0065` 为用户的未兑换授权码提供查询索引。

## 本机验收

隔离 Docker PostgreSQL 17.12 中，新增合同先复现接口返回 404。修复后，默认配置的 OAuth 合同 15 项通过。测试用已登记设备会话和 S256 换取真实 SDK 令牌，验证 webhook 入队失败时整笔回滚、跨应用和开发者令牌拒绝、并发请求只成功一次、旧授权码无法兑换，以及其他应用的令牌继续有效。

开启 `redis-cache` 后，用同样隔离的 PostgreSQL、Redis、本机 Chrome 和现有 Dimina/WASM 宿主夹具运行完整 OAuth 合同，21 项全部通过。OpenSpec 严格校验、Rust 格式和 SDK 代码生成一致性检查通过。详细设计全量扫描仍报此前存在的两个 C ABI 回调名与 API 目录不匹配。

## 剩余工作

F6 仍为 **48/73**。7.2 继续跟踪 Rust 与原生客户端的撤销调用和本地凭据清理、Store 云同步及旧 `AuthManager` 迁移。宿主跨应用撤销、租户端撤销和已建立的 Wire2 会话处理还需单独验收。
