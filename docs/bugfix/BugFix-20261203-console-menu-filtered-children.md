# 控制台列表在详情权限过滤后的路由

`auth.menu` 可返回一个获准的列表节点，同时过滤所有详情节点。列表的种子组件是 `layout.base`。Elegant Router 会按单层路由解释没有子节点的顶层列表，并要求一个视图。在三端路由转换中复现 `/apps`、`/host-apps`、`/tenants` 均无法匹配组件。

菜单适配为保留的列表补上 `layout.base$view.<route>`，三端转换复用原有列表视图。用 Vitest 与真实 Vue Router 验证这三个路径能解析到组件，并断言原本未获准的详情路由仍缺席。空菜单保持空。 [菜单适配设计](../detailed-design/frontend/consoles.md#51-静态--动态模式与后端菜单)
