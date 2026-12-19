# BF-20261203-F3-AUTH-12 Casbin 控制台策略种子

本地合约首次运行时，`admin.analytics.backend.backfill` 找不到平台域的策略。旧启动只创建兼容 URL 策略，控制台守卫按方法 ID 和 `call` 查找。

生成器从 `docs/product/permissions.json` 写出方法权限和内置角色继承。开发者面的组织角色仍由各组织成员关系判定，通用 Casbin 策略通过 `developer_account` 提供。平台角色使用 `*`，租户策略使用租户 UUID，账号角色绑定用 `u:{id}`。本地漂移探针修改生成结果后，检查准确报告了生成文件路径。

已有租户通过只返回 UUID 的数据库入口参与启动初始化。新租户和其策略同一事务提交，注入策略写入失败时租户一并回滚。迁移 0081 的回滚根据原主体只还原实际转换过的记录，保留升级前已采用 `u:` 的绑定。 [认证服务设计](../detailed-design/services/mp-identity.md)
