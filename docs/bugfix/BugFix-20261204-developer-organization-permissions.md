# 开发者组织按钮权限

真实 F3 登录后，Viewer 的应用编辑按钮可见。复现用例报出 `developer_viewer_login ordinary action visibility`，实际 `true`，预期 `false`。同一个账号在一个组织为 Owner、在另一个组织为 Viewer 时，单测也复现了对 Viewer 组织的错误授权。

服务端 `auth.user_info` 给开发者返回账号级方法码，并用 `orgs[].my_role` 提供逐组织成员角色。组织内控件传入资源所属组织，前端取该组织角色与 catalog 允许角色的交集，同时校验服务端按钮码。未知组织和无效角色均无组织权限。全局操作继续使用账号级按钮码。 [身份服务设计](../detailed-design/services/mp-identity.md)

开发者组织权限单测和真实 DeveloperOwner/DeveloperViewer 浏览器对比已通过。测试在授权首页挂载 `v-auth` 与 `GatedButton`，复用应用注册的权限检查。 [单测](../../web/tests/console/developer-permissions.test.ts) · [浏览器用例](../../web/e2e/console-live-login.mjs)
