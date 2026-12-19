# F3 三端开发账号与菜单种子

在已迁移的独立开发库中执行 `RUN_MODE=development mp-server seed console-demo`，通过 `DATABASE_URL` 指定目标库。命令回执返回租户域名及三个账号名。开发者使用邮箱登录，租户员工和运营使用账号名登录。三个账号的本地初始口令在 OpenSpec F3 3.6 中登记。开发者和运营需在真实登录流程完成 MFA，租户账号采用审核员角色。 [F3 任务清单](../../openspec/changes/f3-identity-base/tasks.md)

随 `mp-server` 编译的三个菜单种子覆盖 75 个路由 key。播种安装 58 条动态菜单，剩余常量路由由前端处理。运营菜单作为共享后台菜单安装，开发者与租户菜单限定在示例租户域。Casbin 根据 catalog 方法绑定过滤菜单。命令在一个事务中完成，并发重跑复用账号和菜单。非 development 环境在连接数据库前拒绝。 [身份服务设计](../detailed-design/services/mp-identity.md#6-菜单同步)

本地 Docker PostgreSQL 17.12、Redis 与实际 API 进程通过 7 项回归。验证三端登录和非空 `auth.menu`，覆盖开发者组织所有者、开发者及运营 MFA、租户审核员看不到设置和审核模板、跨面令牌拒绝以及菜单冲突后的回滚。`node scripts/check-menu-seed.mjs` 校验三份种子。隔离副本移除 `reviews` 条目后退出 1，报告该 key 缺失。

后端开发环境验收完成。F8 浏览器使用正式 SDK 进行密码登录、MFA 和动态菜单渲染仍由前端接线任务负责。GitHub 工作流目前手动停用，PR 验收待记录。
