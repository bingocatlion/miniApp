# BF-20261126-14 通话状态仓储使用 IM 迁移

初始化通话状态仓储时执行了 `CREATE TABLE` 和 `CREATE INDEX`。已按规范迁移的数据库中，普通 IM 应用角色仍因缺少 `CREATE` 权限失败。原读写也依赖未限定的表名及未设租户的连接。

- 仓储启动用只读查询检查迁移安装的 `ab_im.p2p_call_states`。读写和清理按 app 进入租户事务，状态变更用 `UPDATE … RETURNING` 读取本次结果。
- PG17 回归覆盖无 `CREATE` 权限、`search_path=public`、相同通话 ID 在两租户隔离、未映射 app 拒绝、错误状态、缺少记录、清理时间边界及 SQL 谓词。
