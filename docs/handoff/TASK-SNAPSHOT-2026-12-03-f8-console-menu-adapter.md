# F8 三端动态菜单适配

`@mp/console-sdk-adapter/menu-to-elegant` 接收当前 `auth.menu` 的节点数组及设计中的带 `home` 对象，返回 Elegant 路由。它保留获准的路由层级和动态参数，把后端菜单字段映射到路由元数据，并从获准路由选择首页。三端公共路由通过 `getConstantRoutes(createStaticRoutes)` 从本地初始化。 [菜单详细设计](../detailed-design/frontend/consoles.md#51-静态--动态模式与后端菜单)

后端过滤详情权限后，开发者 `/apps`、租户 `/host-apps`、运营 `/tenants` 仍能解析到列表视图。Vitest 使用各端真实 Vue Router 转换确认列表可访问且详情路由缺席。工作区 71 项测试、类型检查、依赖边界、Lint 与菜单种子一致性检查通过。 [回归记录](../bugfix/BugFix-20261203-console-menu-filtered-children.md)

F8 6.1 已完成，F8 共完成 16/56 项。动态模式经生成 SDK 请求 `auth.menu`、挂载获准菜单及 Playwright 登录旅程由 F8 6.2 跟踪。
