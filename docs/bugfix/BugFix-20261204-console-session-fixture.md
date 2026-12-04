# 控制台会话撤销测试的资料探针

使用本机 Docker 复跑 `console_refresh_postgres_contract_test` 时，改密回滚与登出前的正常会话探针都返回 HTTP 503，原断言期望 200。局部 Actix 测试应用先在 `/user/info` 注册了正式资料路由，正式处理程序需要测试进程未安装的导航依赖。

在两项夹具中复用同一套路由配置，先挂载测试探针，再挂载正式改密和登出处理程序。保留认证、租户隔离和受限 PostgreSQL 会话检查，以及事务回滚、并发改密、Redis 撤销标记和其他会话继续可用的断言。资料和菜单由独立 API 进程的 `console_runtime_postgres_contract_test` 验证。 [同类菜单夹具修复](BugFix-20261204-console-mfa-menu-fixture.md)
