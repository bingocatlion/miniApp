# 三端控制台菜单清单

开发者控制台交付 19 条路由，租户管理平台 25 条，运营后台 31 条。三份清单提供 key、完整路径、父级、词条 key、图标、顺序、页面角色、常量和隐藏标记，并覆盖按目录生成的分组路由。 [开发者](../../web/apps/developer/menu-keys.json) · [租户](../../web/apps/tenant/menu-keys.json) · [运营](../../web/apps/operations/menu-keys.json)

契约用例核对详细设计、Elegant Router 生成物和运行时元数据。Vue 类型检查、依赖边界、Lint、四应用生产构建和 52 项 Vitest 通过。本地 Chrome 使用静态路由与资料夹具，打开三端各自的列表和参数详情，检查角色拦截并验证菜单图标从本地注册的数据渲染。未登录访问邀请链接时，守卫在挂载前转到登录并保留原查询参数。浏览器阻断了外部请求。

开发者文档菜单使用 `/docs` 作为独立入口，复用现有的受域名约束的文档 iframe。列表父路由使用 `overview.vue` 保留默认页面。新增页面提供路由骨架，对应业务由各阶段接入。 [路由设计](../detailed-design/frontend/workspace.md#三端菜单清单)

F3 3.6 已记录清单来源。种子须使用当前 catalog 与 Casbin 决定方法访问，例如 `admin.tenants.list` 当前只授予 `PlatformAdmin`。F8 1.7 的前端验收通过，后端种子、三面登录联调和 PR 引用仍待验证。
