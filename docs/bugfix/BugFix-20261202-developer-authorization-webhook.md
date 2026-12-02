# 首次开发者授权 webhook

本机 PostgreSQL 17 与 Redis 已复现首次批准签发授权码后，生产和 sandbox 的 `user.authorized` 订阅均未生成待投递记录。合同断言要求两个订阅各得到一条带持久配对 OpenID 和实际范围的记录。

同意 upsert 以实际写入的行 ID 判断是否首次插入。只有首次插入才查询同小程序的启用订阅并写入 webhook outbox。需要租户派生密钥时，先回滚试写并在事务外加载密钥，随后重新核验授权并提交。OpenID 映射、同意、授权码、分析和 webhook 入队共用一个租户事务。 [Auth 服务设计](../detailed-design/services/mp-auth.md)

本机 Docker PG17、Redis 与本地开发 KMS 的 11 项 OAuth 合同测试通过。覆盖生产及 sandbox 分别入队、持久 OpenID 的派生值、本次实际 scope、再次批准无重复记录，以及撤掉 outbox 写权限后的事务回滚。恢复写权限后，重新发起授权成功。验收范围覆盖 Auth 到待投递队列。 [合同测试](../../crates/mp-server/tests/sdk_authorize_postgres_contract_test.rs)
