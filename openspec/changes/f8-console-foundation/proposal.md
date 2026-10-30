# Proposal

## Why

三个控制台（开发者、租户、运营）与官网要共用一套前端底座，并把业务请求逻辑集中在 `@mp/console-sdk`。基座阶段要先把 soybean-admin main v2.3 的工程、请求层适配、登录、菜单与按钮码打通，MVP 期间前端只写页面。

## What Changes

- 基于 soybean-admin main v2.3.0（Vue 3.5、NaiveUI 2.45、elegant-router、`@sa/axios`）建立 `web/apps/{developer,tenant,operations,website}` 与 `web/packages/{console-sdk-adapter,shared,locales,…}`。
- fork agent-code-platform `frontend/packages/{sdk,api-client}` 为 `@mp/console-sdk`：wasm 加载与多实例、`management-dev` / `-tenant` / `-ops` 三个子 feature 分包、TS 回退 `HttpClientService`、请求管线（request_id、expected_revision、重试类别 R0–R4、单飞刷新、`X-Tenant-Id`、限流头）、composables（`useSdk`、`useAuth`、`useMenus`、`useAccessCodes`、`useList`、`useMutation`）。
- `createFlatRequest` 改为 console-sdk 薄适配；退出登录码 1102、弹窗退出 1200 / 1301 / 1303、刷新 1101；动态菜单适配为 elegant-router 的 `getUserRoutes` 形状；`hasAuth(code)` 读方法 ID 权限码。
- 接入 f1 生成器的 TS 类型与权限码；i18n（zh-CN / en-US / ja-JP）与租户覆盖词条合并；租户品牌主题注入（NaiveUI `themeOverrides`）；官网骨架。
- Playwright 旅程（登录、菜单、按钮显隐）与控制台 SDK 面矩阵测试。

泳道与工期：FE 主导，第 1–14 周。闸口 G1（四个应用骨架可启动）、G4（三个控制台能登录并拿到动态菜单与按钮码）。

不在范围：业务页面（MVP1 起按阶段交付）；运营后台实时窗（MVP5）。

## Capabilities

### New Capabilities
- `console/foundation-shell`：控制台应用的路由模式、登录与退出、菜单与按钮权限、i18n、品牌主题与错误处理行为。
- `console/management-sdk`：控制台管理面 SDK 的分包、请求管线、重试与凭据规则。

### Modified Capabilities

（无）

## Impact

- 代码：`web/` 全部；`sdk/bindings-wasm` 的控制台构建。
- 依赖 f1（生成器）、f3（三套控制台认证）、f6（wasm 内核）。
- 对应 F 退出标准第 5 条。
