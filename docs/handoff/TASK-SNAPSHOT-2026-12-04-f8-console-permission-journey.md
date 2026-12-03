# F8 10.5 三面 WASM 登录与按钮权限

本地 Chrome 启动三个真实控制台，使用回环模拟网关和 `VITE_MP_SDK_WASM=Y`。三面的有权与受限账号共六条旅程通过。登录页和资料、菜单初始化期间无 WASM 请求，进入授权菜单后读取 `readiness().engine` 为 `wasm`。授权读写由 WASM 发出，浏览器和网关均核验了路径、方法和 Bearer，写请求的头部与正文使用同一 UUIDv7。 [Playwright 用例](../../web/e2e/console-permission-journey.mjs)

| 管理面 | 有权账号 | 受限账号 | 普通操作 | 危险操作 |
| --- | --- | --- | --- | --- |
| 开发者 | DeveloperOwner | DeveloperViewer | 更新小程序 | 轮换小程序密钥 |
| 租户 | TenantOwner | TenantHostAdmin | 更新宿主应用 | 封禁宿主应用 |
| 运营 | PlatformAdmin | PlatformReviewer | 恢复小程序 | 强制下架并进入待审批 |

有权账号读到额外数据并执行两个动作。受限账号只注册获授菜单，额外读取不发请求，普通按钮隐藏，危险按钮禁用并显示所需角色。测试在授权的占位路由上挂载验收组件，使用真实应用提供的权限指令、控件和 SDK。 [权限设计](../detailed-design/frontend/consoles.md#52-按钮码-hasauthcode)

Console SDK 210 项和 Web 166 项单测通过。三面菜单种子检查、OpenSpec 严格验证和原有版本、懒加载与 404 回退浏览器验收通过。

F8 进度为 **39/56**。下一阶段为 11.1，在本地接入 F3 API 与种子账号。
