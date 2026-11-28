# 原生 Wire2 文件队列的真实后端验收

旧用例没有配置握手网关公钥，随后还使用已经退役的合成 Web token 路径。补齐真实设备绑定后，受限 PostgreSQL 服务账号在授权策略复核时执行遗留 DDL，Wire2 返回 `AUTH_SESSION_SERVICE_UNAVAILABLE`。继续验证发现，未提议 `im.envelope.v2` 的连接会被归入普通收发角色，文件 RPC 返回 403。

策略查询从已迁移的表读取，在事务内设置经过验证的租户作用域。回归用例以无 schema 建表权限的服务账号读取一条实际策略，并检查其他租户无匹配策略。原生文件测试使用 HTTP 端点签发的设备绑定令牌，在三条 Wire2 连接上证明同一设备。两条专用连接协商 v2，通过首个 `WITHOUT_UPDATES` 文件 RPC 确定角色。

本机 PG17、Redis、真实 `mp-server` 和本地文件存储通过原生后端门禁。测试检查并行上传、RPC 下载字节、正常连接与文件连接的流量隔离、HTTP 暂停恢复和取消、资源任务临时文件清理。 [运行命令](../detailed-design/testing/strategy.md#原生-wire2-文件队列)
