# 开发者 OAuth 同意决策

设备授权入口已生成 Redis 同意引用，提交决策时返回 404。接入拒绝后，部分批准用例仍收到平台码 1003，期望对界面未展示的 scope 返回 3412。这两个失败由本机 Docker 的 PG17 和 Redis 合同测试复现。

同意端点复查当前设备会话，对租户、账号和设备匹配的记录执行原子比较删除。绑定不符、引用过期及引用被消费均返回 3411。用户拒绝直接返回 `denied`。批准只接受已展示的 scope；再次校验当前客户端、回调地址、宿主绑定、小程序与 scope 策略。当前策略要求新的交互同意时，宿主重新发起 authorize。 [服务设计](../detailed-design/services/mp-auth.md#6-consentpost-oauth2authorizeconsent)

批准事务合并 `mp_auth.consent` 的当前记录，随后写入哈希授权码和 `ConsentGranted` outbox。需要再次确认的 scope 只进入本次授权码。返回的 `granted_scopes` 与授权码记录一致。测试使用受限 `mp_auth_app` 登录，覆盖错配设备、拒绝、重放、部分批准、未展示的 scope、精确回调地址、PKCE 和分析事件。 [合同测试](../../crates/mp-server/tests/sdk_authorize_postgres_contract_test.rs)

最终 OAuth 合同 9 项通过，F7 OpenSpec 严格验证通过。回调地址在授权后变更时返回 3411，未留下同意、授权码或分析记录。

F7 9.3 继续跟踪首次 `user.authorized` webhook、机密客户端兑换和宿主 Worker 验收。
