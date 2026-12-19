# 控制台与官网前端详细设计（soybean-admin v2.3.0）

> 决策 D1：基座为 soybean-admin **main 分支 v2.3.0**（Vue 3.5.43 + NaiveUI 2.45.3 + `@elegant-router/vue` 0.3.8 + `@sa/axios` + pnpm monorepo `packages/*`，`vite-plus`，`VITE_*` 环境变量）。v3（ubean / `@soybeanjs/fetch`）不用；架构文档 P27 中引用 v3 的 `src/request/factory.ts`、`@ubean/i18n`、`@vean/theme` 一律按本文件替换为 v2.3 对应物。
> 来源标注：`[搬: 路径]` 直接迁移；`[参: 路径]` 参考；`[新]` 新写。soybean 路径均指 `soybean-admin` 仓库 `origin/main`。agent-base 路径指 `agent-code-platform` 仓库。
> 上游契约：`api/catalog.md`（方法 ID = 按钮码）、`_conventions/error-codes.md`、`db/state-machines.md`、`sdk/console-sdk.md`。

## 1. 仓库布局

架构文档 R 节写的是 `web/developer` 等平铺目录；为保留 soybean 的 `pnpm-workspace.yaml`（`packages: ['packages/*']`）与 `@sa/*` 工作区包，本设计决定改为 `web/apps/*` + `web/packages/*` 两层（架构文档 R 节下一版同步）。

```text
web/
  package.json                 # [参: soybean package.json] scripts: dev/build/typecheck/lint/gen-route/test/e2e；pnpm@12.10.1，node>=20.19（soybean engines）
  pnpm-workspace.yaml          # [搬] packages 改为 ['apps/*','packages/*']；保留 catalog（vite-plus、typescript）
  apps/
    developer/                 # 开发者平台  developer.example.com  aud mp-dev
    tenant/                    # 租户管理平台 console.example.com + 租户自定义域名  aud mp-tenant
    operations/                # 平台运营后台 ops.example.com  aud mp-ops
    website/                   # 官网 + 账户 H5（我的授权）  www.example.com
  packages/
    axios/                     # [搬: packages/axios] 保留，仅 TS 回退路径与官网公开接口使用
    hooks/                     # [搬: packages/hooks] useTable/useLoading/useBoolean 等
    materials/ color/ utils/ uno-preset/ scripts/   # [搬] 原样
    console-sdk-adapter/       # [新] @mp/console-sdk-adapter：把 @mp/console-sdk 装成 soybean 的 request/auth/route 形状（§3–§5）
    shared/                    # [新] @mp/web-shared：角色常量、按钮码常量（由 catalog 生成）、labels 枚举映射、错误码→文案、品牌注入、公共组件
    locales/                   # [新] @mp/web-locales：zh-CN / en-US / ja-JP 词条（route.* / page.* / labels.* / error.*）
  e2e/                         # [新] Playwright 旅程（§13）
```

每个 `apps/<x>` 是一份 soybean `src/` 的拷贝（`layouts/`、`store/modules/{app,theme,tab,route,auth}`、`router/`、`plugins/`、`typings/` 原样 `[搬]`），只替换 `src/service/`、`src/views/`、`src/locales/langs/`、`.env*` 与 `src/router/routes/index.ts` 里的 `customRoutes`。四个 app 互不引用；依赖方向 `apps/* → packages/console-sdk-adapter → @mp/console-sdk`，`apps/* → packages/shared → packages/locales`。CI 用 `dependency-cruiser` 阻断 `apps/developer ↔ apps/tenant ↔ apps/operations` 相互 import。

| 应用 | 编译的 SDK 面 | 凭据 | 布局 | 自定义域名 |
|---|---|---|---|---|
| developer | `management(dev)` | Bearer JWT aud `mp-dev`（D18） | base | 否 |
| tenant | `management(tenant)` | Bearer JWT aud `mp-tenant` | base + 品牌注入（§10） | 是，`server_name` 通配 |
| operations | `management(ops)` + `realtime`（可选，feature im） | Bearer JWT aud `mp-ops` | base + 顶栏租户切换器 | 否 |
| website | 无（`@sa/axios` 直接调 `/api/v1/public` 与 `/v1/open/authorizations`） | 匿名 / 用户 token（账户 H5） | blank | 否 |

## 2. 环境变量（每个 app 的 `.env`、`.env.test`、`.env.prod`）

`[搬: soybean .env]` 保留全部键，改值如下；新增 `VITE_MP_*`。

| 变量 | developer | tenant | operations | website | 说明 |
|---|---|---|---|---|---|
| `VITE_APP_TITLE` | MP Developer | MP Console（登录后被租户 `name` 覆盖） | MP Ops | MP | |
| `VITE_BASE_URL` | `/` | `/` | `/` | `/` | |
| `VITE_AUTH_ROUTE_MODE` | `dynamic` | `dynamic` | `dynamic` | `static` | 三控制台菜单来自 `auth.menu`；官网全是 `constant` 路由 |
| `VITE_ROUTE_HOME` | `home` | `home` | `home` | `home` | 动态模式下由 `/menu/user` 的 `home` 覆盖 |
| `VITE_ROUTER_HISTORY_MODE` | `history` | `history` | `history` | `history` | Nginx `try_files` |
| `VITE_SERVICE_BASE_URL` | `https://api.example.com/api/v1/dev` | `https://api.example.com/api/v1/tenant` | `https://api.example.com/api/v1/admin` | `https://api.example.com` | 开发期 `VITE_HTTP_PROXY=Y` + `/proxy-default` → `http://127.0.0.1:8080` `[搬: build/config/proxy.ts]` |
| `VITE_OTHER_SERVICE_BASE_URL` | `{"open":"https://api.example.com/v1/open","public":"https://api.example.com/api/v1/public"}` | 同左 | 同左 | 同左 | `getServiceBaseURL` 已支持 `[搬: src/utils/service.ts]` |
| `VITE_SERVICE_SUCCESS_CODE` | `0` | `0` | `0` | `0` | 信封 `code` 整数 0（`api-conventions.md` §2） |
| `VITE_SERVICE_LOGOUT_CODES` | `1102` | `1102` | `1102` | — | `TokenInvalid`：静默登出 |
| `VITE_SERVICE_MODAL_LOGOUT_CODES` | `1200,1301,1303` | `1200,1301,1303` | `1200,1301,1303` | — | `UserDisabled`、`TenantSuspended`、`TenantInactive`：弹窗后登出（R23；三控制台同一组，ops 账号属 system tenant 时 1301/1303 不会出现但保留以免分叉） |
| `VITE_SERVICE_EXPIRED_TOKEN_CODES` | `1101` | `1101` | `1101` | — | `TokenExpired`：单飞刷新后重放一次（R1） |
| `VITE_STATIC_SUPER_ROLE` | `DeveloperOwner` | `TenantOwner` | `PlatformAdmin` | — | 仅 static 模式调试用 |
| `VITE_STORAGE_PREFIX` | `MP_DEV_` | `MP_TNT_` | `MP_OPS_` | `MP_WEB_` | localStorage 隔离 |
| `VITE_MP_SURFACE` `[新]` | `dev` | `tenant` | `ops` | `public` | 传给 `initConsoleSdk({surface})` |
| `VITE_MP_SDK_WASM` `[新]` | `Y` | `Y` | `Y` | `N` | `N` 时 console-sdk 走 TS `HttpClientService` 回退 |
| `VITE_MP_BRANDING` `[新]` | `N` | `Y` | `N` | `N` | 启动时读 `public.tenant_branding.get?domain=` |
| `VITE_MP_REALTIME` `[新]` | `N` | `N` | `Y` | `N` | ops 实时审核窗（feature im，默认构建仍 `N`） |
| `VITE_MP_DOCS_URL` `[新]` | `https://www.example.com/docs/` | 同 | 同 | — | 文档中心外链（iframe-page） |
| `VITE_MP_UI_GATES` `[新]` | `Y` | `Y` | `Y` | — | `N` 仅用于 E2E J09：`hasAuth` 恒为真，验证服务端门禁；生产构建 CI 断言为 `Y` |

新增的 `VITE_MP_*` 键必须同步加到每个 app 的 `src/typings/vite-env.d.ts` `ImportMetaEnv`（`[搬]` 文件，追加只读字段）。`VITE_SERVICE_SUCCESS_CODE` 由 soybean 默认 `0000` 改为 `0`。

与架构 P27 的差异：P27 写 `SERVICE_LOGOUT_CODES=1100,1102,1301`。`1100 AuthFailed` 是登录表单的"用户名口令错误"，放进 logout 码会让 `onBackendFail` 吞掉错误提示并 `resetStore()`，因此本设计不把 1100 列入；1301 改入 modal 组。

## 3. 请求层：`@sa/axios` → `@mp/console-sdk` 薄适配

soybean 的 `src/service/request/index.ts` `[搬]` 用 `createFlatRequest` 返回 `{data, error}`；`src/service/api/*.ts` 都以 `request<T>({url, method, data})` 形式调用。本设计保留这个**调用形状**，把实现换成 console-sdk：

```ts
import { createMpApi } from '@mp/console-sdk-adapter';

const { sdk, api, flat } = await createMpApi({
  surface: 'tenant',
  baseUrl: import.meta.env.VITE_SERVICE_BASE_URL,
  engine: import.meta.env.VITE_MP_SDK_WASM === 'Y' ? 'auto' : 'ts',
  getAccessToken,
  refresh,
  clear,
  onLogout: resetSession,
  onModalLogout: openLogoutDialog
});

const menu = await flat(() => api.auth.menu());
```

`flat()` 返回 `{ data, error, pendingApproval? }`。适配器接受网关根地址，也能从包含当前 API 面后缀的地址提取网关。应用可把环境中的数字错误码配置传给 `logoutCodes` 和 `modalLogoutCodes`。`onModalLogout` 只展示提示并在关闭后完成，适配器随后对同一会话调用 `onLogout`。SDK 的单飞刷新语义保持原有契约，适配器将最终收到的 1101 转成 1102 并避免重复登出。

规则（与 `sdk/console-sdk.md` 对齐，单源在 SDK）：

| 关注点 | soybean v2.3 原实现 | 本设计 |
|---|---|---|
| 成功判断 | `isBackendSuccess`: `String(code) === VITE_SERVICE_SUCCESS_CODE` | SDK 内按整数 `code === 0`；`3902 SecondApprovalRequired`（HTTP 202）**不算失败**，生成方法 resolve 为 `PendingApproval{kind:'pending_approval', approval_id}`（`sdk/console-sdk.md` §4 R4），`flat()` 转成 `{pendingApproval}`，页面显示"已登记待第二审批" |
| 刷新 | `handleExpiredRequest` + `refreshTokenPromise` 单飞 `[搬: request/shared.ts]` | SDK 内 single-flight（`[搬: frontend/packages/sdk/src/services.impl.ts` `inflightAuthRefreshPromise`]）；adapter 只提供 `refresher`，内部调 `auth.refresh` |
| 登出码 | `onBackendFail` 读 `VITE_SERVICE_*_CODES` | 适配器支持传入 `VITE_SERVICE_LOGOUT_CODES`（1102）和 `VITE_SERVICE_MODAL_LOGOUT_CODES`（1200/1301/1303）。静默登出直接调 `onLogout`。弹窗按错误码去重，关闭后在会话仍一致时调 `onLogout`。最终的 1101 映射为 1102，1100 永不触发登出 |
| 错误提示 | `showErrorMsg` 去重栈 `[搬]` | 保留；文案取 `error_key` → `@mp/web-locales` `error.*`（与 `error-codes.md` i18n key 同名），不用后端 `message` |
| 幂等 | 无 | SDK 对所有 mutation 自动生成 `request_id`（UUID v7）并随重试复用；页面不生成 |
| 并发修订 | 无 | 页面把 `expected_revision` 放进 body；`3901 RevisionConflict` 映射为 `conflict` 状态（§11） |
| 限流 | 无 | SDK 读 `Retry-After` 退避（R2）。返回 1005 时透传每次响应的 `retryAfterMs`，供页面显示倒计时 |
| 租户切换 | 无 | ops 的 `X-Tenant-Id` 由 `useOpsTenantStore` 调 `sdk.setTenant(tenantRef \| null)`（console-sdk §2） |
| 回退 | — | `VITE_MP_SDK_WASM=N` 或 wasm 加载失败 → `HttpClientService`（TS）同形实现；官网不装 wasm |

`src/service/api/*.ts` 的函数按 catalog 资源分文件：`auth.ts`、`orgs.ts`、`apps.ts`、`versions.ts`、`releases.ts`、`oauth-client.ts`、`analytics.ts`、`search.ts`、`inbox.ts`（developer；其余 app 同理）；每个函数形如 `export const submitReview = (ver: string, b: DevVersionsSubmitReviewRequest) => mp.flat(() => mp.api.versions.submitReview(ver, b))`，函数名 = 方法 ID 去前缀与资源段后的驼峰 verb（与 console-sdk §3 TS 命名一致）。soybean 的 `createFlatRequest` 实例只保留给 website（`@sa/axios`）。禁止手写 catalog 之外的 URL（CI `scripts/gen-sdk.mjs --check` 用 AST 校验 `service/api` 只引用生成方法）。

## 4. 认证 store 改动

`[搬: src/store/modules/auth/index.ts]` 保留 `token / userInfo / isLogin / login / initUserInfo / resetStore / checkTabClear`。改动：

| 项 | 原 | 改 |
|---|---|---|
| `Api.Auth.LoginToken` | `{token, refreshToken}` | `{access_token, refresh_token, expires_in, user}`（`auth.login`）；adapter 在 `loginByToken` 前映射为 `{token: access_token, refreshToken: refresh_token}`，`expires_in` 存 `localStg.tokenExpiresAt` 供预刷新 |
| `Api.Auth.UserInfo` | `{userId, userName, roles, buttons}` | `auth.user_info` 返回 `{user_ref, username, roles[], buttons[], home_path, locale, orgs[]}`；映射 `userId=user_ref, userName=username`，新增 `homePath`、`locale`、`orgs`（developer 用） |
| `login(userName, password)` | 两参数 | `login({username, password, captcha?, totp?})`；`1104 MfaRequired` → 保留 `details.challenge_id`，登录页切到 `totp` 子模块（§6.1） |
| `isStaticSuper` | 读 `VITE_STATIC_SUPER_ROLE` | 保留，仅 static 模式 |
| 语言 | 无 | 加载资料后按 §9 选择语言。租户台用当前员工账号、语言和 `auth.user_info.i18n_override_etag` 匹配缓存。缓存未命中时调用 `tenant.i18n_overrides.list?locale=`。 |
| developer 当前组织 | 无 | 新 store `useOrgStore`（§8），`orgs[]` 为空时路由到 `orgs_create` 引导页 |
| ops 当前租户 | 无 | 新 store `useOpsTenantStore`：`tenantRef \| null`；变更时 `sdk.setTenant(tenantRef)` + `routeStore.resetRouteCache()`，并写 `localStg.opsTenant` |

`auth.logout` 在 `resetStore()` 之前调用一次（吊销 `auth_refresh_sessions`），失败不阻塞本地清理。

运营台顶栏向拥有 `admin.tenants.list` 的账号提供租户切换器。目录使用 `state=active` 和标准分页字段。选择后将公开租户引用传给 SDK，并销毁当前视图和旧的 KeepAlive 实例。刷新时先核对当前账号和有效目录，再恢复该账号保存的引用并安装动态菜单。清空选项或退出清除本地选择。

三个控制台的主动退出由会话 SDK 发起。访问令牌过期时，SDK 使用当前刷新凭据换取新令牌，再重试撤销原会话。退出时记录会话版本与访问令牌，旧请求的迟到响应不会刷新或撤销后来登录的会话。开发代理接收 SDK 自带 API 面前缀的路径，并按代理目标的路径配置确保只转发一份前缀。

三个控制台的密码表单校验账号和密码必填，账号标识及密码格式由认证服务校验。表单把 `username` 与原始密码交给生成的 `auth.login`。认证 store 记录令牌有效期，把 `auth.user_info` 的公开 ID、权限、首页、语言和组织列表映射到本地状态，并在当前语言包可用时切换。1104 的 `challenge_id` 保存在当前登录流程内。

三端收到 1104 后进入 `/login/totp`，向 `auth.mfa.verify` 提交当前 `challenge_id` 与动态验证码或恢复码，换取完整登录凭据。已获取资料但菜单返回 1103 的受限会话进入 `/login/mfa-enroll`，由 `auth.mfa.enroll` 生成本地渲染的验证器二维码和恢复码。绑定确认只替换访问令牌与有效期，复用原刷新令牌并重新加载菜单。二维码配置和恢复码留在登记组件的内存中，页面退出时清除。MFA 写请求接受 SDK 的公用 `request_id` 元数据，其余载荷按操作验证。

`@mp/console-sdk-adapter/vue` 导出 `useAuth`。三个 Pinia store 传入各自的 API、凭据存储和导航回调，共用登录、MFA、退出及资料刷新的状态流转。应用的 `useAuth()` 保留 `hasAuth` 并公开 `login`、`verifyMfa`、`logout` 和 `refreshUser`。同一会话中并发的资料刷新共用一次请求，权限与语言更新只应用到该会话。主动退出的请求同样按会话合并。

```ts
import { PERM } from '@mp/web-shared';
import { useAuth } from '@/hooks/business/auth';

const { refreshUser, hasAuth } = useAuth();
const refreshed = await refreshUser();
const canReview = refreshed && hasAuth(PERM.tenant.reviews.decide);
```

## 5. 路由：elegant-router + 动态菜单

### 5.1 静态 / 动态模式与后端菜单

soybean 的 `routeStore.initAuthRoute()` `[搬: src/store/modules/route/index.ts]` 在 `dynamic` 模式下调 `fetchGetUserRoutes()` 期望 `Api.Route.UserRoute{routes: MenuRoute[], home}`，其中 `MenuRoute extends ElegantConstRoute{id}`（`[搬: src/typings/api/route.d.ts]`）。后端 `auth.menu`（`GET /menu/user`，`[搬: crates/backend/src/api/menu.rs]`）返回的是 Casbin 同步的菜单树。适配器放在 `packages/console-sdk-adapter/src/menu-to-elegant.ts` `[新]`（不放进 `@mp/console-sdk`，SDK 不依赖 elegant-router）；后端只返回 `routers.surface` = 当前面的菜单（schema §1）：

| 后端菜单字段（`routers` 表，`[搬: migrations/2024-12-23-000003_create_routers]`） | `ElegantConstRoute` | 规则 |
|---|---|---|
| `route_name` | `name` | 后端 seed 直接用 elegant key（`apps_detail`） |
| `route_path` | `path` | 原样；动态段 `:app` 等 |
| `component` | `component` | 一级叶子 `layout.base$view.<name>`；父级 `layout.base`；子叶 `view.<name>`；后端只存 `view.<name>`，adapter 按层级补 `layout.base$` |
| `i18n_key`、`icon`、`order`、`hide_in_menu`、`keep_alive`、`roles[]`、`constant` | `meta.*` | 一一对应；`meta.title` = i18n_key 最后一段 |
| `children[]` | `children` | 递归 |
| `home` | `UserRoute.home` | 菜单响应顶层 `home` 缺省取 `auth.user_info.home_path` 去 `/` |

`mp-server` 当前 `auth.menu` 直接返回菜单节点数组。适配器也读取这套字段 `id`、`name`、`path`、`component`、`redirect`、`meta.title`、`meta.icon`、`meta.hide_menu` 和 `children`，并将数字 ID 转成字符串。`home_path` 当前为 `/`，适配器从获准路由中选择 `home`，缺少该路由时使用第一条可见且无需参数的路由。空菜单返回空路由及缺省首页。顶层列表的详情被权限过滤后，适配器为仍获准的列表补上所属视图，三端路由转换读取已有的列表视图映射。

动态模式通过生成的 `auth.menu` 加载已授权路由。注册前用本地清单校验路由 key、路径与父级关系，并补齐词条及排序。侧栏通过 `useMenus` 读取已挂载菜单。会话有资料权限且菜单返回 1103 时留在登录页等待 MFA 登记。

规则：

1. 三控制台 `VITE_AUTH_ROUTE_MODE=dynamic`；本地开发可切 `static`（`pnpm gen-route` 由 `src/views` 目录生成 `src/router/elegant/routes.ts` `[搬]`），两种模式的 route key 必须一致——CI 任务 `scripts/check-menu-seed.mjs` 比对 `src/router/elegant/routes.ts` 与后端 `api/menu/<app>_menu_seeds.json`（`[参: crates/backend/src/api/menu/admin_feature_menu_seeds.json]`）的 key 集合。
2. 常量路由（`login`、`403/404/500`、`iframe-page`、`invites-accept`、`verify-email`）由 adapter 的 `getConstantRoutes()` 直接返回本地 `createStaticRoutes().constantRoutes` `[搬: src/router/routes/index.ts]`，不请求后端。`invites-accept` 由路由守卫在挂载前检查会话，未登录跳 `login?redirect=<当前 URL>`。
3. 路由守卫 `[搬: src/router/guard/route.ts]` 的 `meta.roles` 判定保留；角色名用 E 节规范名（`DeveloperAdmin` 等）。
4. 菜单 `meta.roles` 为空时表示"该面任意登录角色"，按钮级再用 `hasAuth(code)` 收紧。

### 5.2 按钮码 `hasAuth(code)`

`[搬: src/hooks/business/auth.ts]` `useAuth().hasAuth(codes)` 读 `authStore.userInfo.buttons`。`buttons[]` 由后端 `auth.user_info` 从 `permissions.json` 生成的 Casbin 策略计算：元素 = catalog 方法 ID（`dev.releases.create`）。前端用法：

```vue
<NButton v-auth="PERM.dev.releases.create" @click="openRelease">发布</NButton>
<GatedButton :code="PERM.tenant.apps.forceOffline" @click="forceOffline">强制下架</GatedButton>
```

- 列表页"查看"类按钮不做门控（能进页面即可看）；所有 mutation 按钮必须门控。
- 危险动作（删除、吊销、封禁、强制下架、回滚、轮换密钥）采用 **禁用不隐藏** + `title` 原因（`[参: agent-base detailed-design/frontend/README.md §4]`），其余动作用 `v-if`。
- 按钮码常量由 `scripts/gen-sdk.mjs` 生成到 `packages/shared/src/perm-codes.ts`（`export const PERM = { dev: { releases: { create: 'dev.releases.create' } } } as const`），页面引用常量而非字面量；ESLint 规则 `mp/no-literal-perm-code`。
- `gateReason(code)` 从 `permissions.json` 的 `methods[code].roles` 读取所需角色。`Plus` 角色组显示基础角色，例如轮换密钥时提示“需要 DeveloperAdmin（当前 DeveloperEditor）”。授权判断读取当前已登录且未受限会话的 `buttons[]`。
- `@mp/console-sdk-adapter/vue` 导出 `GatedButton`、`useAccessCodes` 和 `createAuthDirective`。三端启动时注册 `v-auth` 并提供实时权限。`mp/no-literal-perm-code` 检查脚本及 Vue 模板中的字面量权限码。普通构建要求 `VITE_MP_UI_GATES=Y`，`--mode test` 可以使用 `N` 做本地服务端门禁验收。
- 开发者在组织内操作时，页面以资源所属组织 `orgRef` 调用 `hasAuth(code, orgRef)`，或使用 `v-auth:[orgRef]` 和 `<GatedButton :org-ref="orgRef">`。按钮码必须同时存在于服务端授权清单，并符合该组织的 `orgs[].my_role` 在 catalog 中的要求。组织未知或成员角色无效时，组织权限拒绝，账号级入口仍按服务端授权显示。`useMutation` 可传入 `hasAuth: code => access.hasAuth(code, orgRef)`，使提交与按钮使用同一权限判断。

## 6. 路由树

全局（三控制台）：顶栏 `GlobalInbox` 铃铛组件 `[新]`，60 s 轮询 `<surface>.inbox.list?unread=true`（`dev` / `tenant` / `admin`，catalog §8b），抽屉内"全部已读"调 `<surface>.inbox.mark_read{all:true}`，单条点击调 `mark_read{ids:[id]}` 并跳 `link`；对该面所有登录角色可见。

读权限门控：页面内的 tab、卡片、表格若其读方法（§6.5）不在 `buttons[]` 中，则**隐藏**（不是禁用），避免 1103 弹错；`buttons[]` 含 query 方法 ID（`permissions.json` 对 query 同样生成 Casbin 策略）。

命名：elegant-router 目录式，`views/apps/detail/[app].vue` → key `apps_detail`，path `/apps/detail/:app`。详情页内部页签用 `?tab=` 查询参数 + `modules/` 子组件（不展开为子路由，避免动态段位于中间）。`角色` 列为 `meta.roles`（空 = 该面所有角色）；`按钮码` 列列出页面使用的 mutation 方法 ID；`组件` 列为 NaiveUI 关键组件。i18n key 前缀 `route.<key>`、`page.<module>.*`。

### 6.1 developer（`apps/developer`）

开发者注册与邮箱验证使用 `/login/register` 和 `/login/verify-email`。旧 `/verify-email` 链接保留参数并转到登录子模块，验证成功后从地址栏清除令牌。注册页面使用 catalog 表单规则，并将 `1201` 和 `1001` 字段错误显示在相应输入框。 [本地验收](../../handoff/TASK-SNAPSHOT-2026-12-04-f8-developer-registration.md)

| key | path | 页面 | 角色 | 按钮码 | 组件 / store |
|---|---|---|---|---|---|
| `login` | `/login/:module(pwd-login\|register\|reset-pwd\|totp\|verify-email)?` | 登录（constant，blank） `[搬: views/_builtin/login]`，去掉 `code-login`、`bind-wechat`，新增 `totp`、`verify-email` | — | `auth.login`、`auth.register`、`auth.verify_email`、`auth.password.reset` | NForm、NInput、useCaptcha `[搬]`；authStore |
| `invites-accept` | `/invites/accept` | 接受邀请（需登录，`hideInMenu`） | 任意 | `dev.invites.accept` | NResult |
| `home` | `/home` | 工作台：我的组织、待办（校验失败 / 被驳回 / 灰度中）、配额用量卡（仅 `hasAuth('dev.usage.get')`，即 Admin+） | 全部 | — | NGrid、NStatistic、`useEcharts` `[搬: hooks/common/echarts.ts]`；orgStore |
| `orgs` | `/orgs` | 组织列表 + 创建 | 全部 | `dev.orgs.create` | NDataTable、NModal |
| `orgs_detail` | `/orgs/detail/:org` | 组织详情：tab 资料 / 成员 / 邀请 / 用量（成员、邀请、用量 tab 仅 Admin+，按 `dev.members.list`、`dev.usage.get` 门控） | 全部 | `dev.orgs.update`、`dev.orgs.transfer_ownership`、`dev.orgs.delete`、`dev.members.invite`、`dev.members.change_role`、`dev.members.remove` | NTabs、NDataTable、NPopconfirm、NProgress（配额） |
| `apps` | `/apps` | 小程序列表（按当前组织，筛选 state/listing） | 全部 | `dev.apps.create` | NDataTable、`useTable` `[搬: packages/hooks/use-table.ts]`、StatusBadge |
| `apps_create` | `/apps/create` | 登记小程序（`hideInMenu`）；成功后弹 `app_secret` 一次性展示 | Editor+ | `dev.apps.create` | NForm、NUpload（图标）、SecretRevealModal |
| `apps_detail` | `/apps/detail/:app` | 小程序详情，tab：overview / versions / reviews / releases / host-bindings / credentials / webhooks / authorizations / analytics / files / i18n；host-bindings、credentials、webhooks、authorizations、files 五个 tab 只对 Admin+ 显示（读方法均为 Admin+） | 全部 | `dev.apps.update`、`dev.apps.delete`、`dev.apps.i18n.put`、`dev.apps.secret.rotate`、`dev.apps.capabilities.request`、`dev.apps.host_bindings.request`、`dev.apps.delist`、`dev.apps.relist`、`dev.releases.create/rollout/rollback`、`dev.oauth_client.update`、`dev.oauth_client.secret.rotate`、`dev.oauth_client.webhook.test`、`dev.webhooks.deliveries.redeliver`、`dev.files.delete` | NTabs（`?tab=`）、各 `modules/*.vue`（§7） |
| `versions_upload` | `/versions/upload/:app` | 上传版本（`hideInMenu`） | Editor+ | `dev.versions.upload`、`dev.versions.upload_sessions.create/complete/abort` | §7.1 |
| `versions_detail` | `/versions/detail/:ver` | 版本详情：校验报告、页面列表、分包体积、两级审核结果、下载 | 全部 | `dev.versions.submit_review`、`dev.versions.withdraw`、`dev.versions.download` | NDescriptions、NTree（包结构）、NTimeline（审核）、NAlert |
| `search` | `/search` | 本组织小程序 / 版本检索 | 全部 | — | NInput、NList、高亮 |
| `account` | `/account` | 账号：资料、改密、MFA、语言 | 全部 | `auth.password.change`、`auth.mfa.enroll/verify/disable` | NForm、NQrCode（TOTP） |
| `docs` | `/docs` | 文档中心（`VITE_MP_DOCS_URL`），复用 `/iframe-page/:url` 的文档视图 | 全部 | — | |
| `403/404/500` | | `[搬]` | | | |

### 6.2 tenant（`apps/tenant`）

| key | path | 页面 | 角色 | 按钮码 | 组件 / store |
|---|---|---|---|---|---|
| `login` | `/login/:module(pwd-login\|reset-pwd\|totp)?` | 登录（品牌 Logo / 主色已注入） | — | `auth.login` | |
| `home` | `/home` | 租户看板（§7.5） | 全部 | — | echarts |
| `host-apps` | `/host-apps` | 宿主 App 列表 / 登记 | TenantOwner、TenantAdmin、TenantHostAdmin（`tenant.host_apps.list/get` 已放宽到 TenantHostAdmin+，只见 `host_app_admin` 名下 App；创建 / 编辑 / 停用按钮仍只对 TenantAdmin 显示） | `tenant.host_apps.create`、`tenant.host_apps.update`、`tenant.host_apps.suspend`、`tenant.host_apps.unsuspend` | NDataTable |
| `host-apps_detail` | `/host-apps/detail/:host` | 宿主详情：资料（TenantAdmin+）、Host Key（签发 / 轮换 / 吊销，secret 一次展示）、上架绑定、推送凭据（feature im，`VITE_MP_REALTIME` 无关，按 `hasAuth` 显示） | TenantOwner、TenantAdmin、TenantHostAdmin | `tenant.host_apps.keys.create/rotate/revoke`、`tenant.host_bindings.decide`、`tenant.host_apps.push_credentials.put/delete` | NTabs、SecretRevealModal、NCountdown（rotating 7 天） |
| `host-bindings` | `/host-bindings` | 待批准上架绑定队列 | TenantOwner、TenantAdmin、TenantHostAdmin | `tenant.host_bindings.decide` | NDataTable、ConfirmReasonDialog |
| `developer-orgs` | `/developer-orgs` | 开发者组织：入驻审批、封禁 | TenantOwner、TenantAdmin | `tenant.developer_orgs.approve/suspend/unsuspend` | NDataTable、NTag |
| `developer-orgs_detail` | `/developer-orgs/detail/:org` | 组织资料、成员、小程序、用量 | 同上 | 同上 | NDescriptions |
| `apps` | `/apps` | 本租户小程序 | TenantOwner、TenantAdmin | `tenant.apps.force_offline/restore/suspend/unsuspend` | NDataTable、ConfirmReasonDialog |
| `apps_detail` | `/apps/detail/:app` | 小程序：版本、发布、能力申请裁决 | TenantOwner、TenantAdmin | `tenant.apps.capabilities.decide` + 上行 | NTabs |
| `reviews` | `/reviews` | 租户审核队列（§7.2） | TenantOwner、TenantAdmin、TenantReviewer | `tenant.reviews.claim/release/decide` | NDataTable、NBadge |
| `reviews_detail` | `/reviews/detail/:id` | 审核工作台：包信息、校验报告、模板 checklist、裁决 | 同上 | `tenant.reviews.claim/release/decide` | §7.2 |
| `review-templates` | `/review-templates` | 审核模板 CRUD | TenantOwner、TenantAdmin | `tenant.review_templates.create/update/delete` | NDynamicInput |
| `users` | `/users` | 终端用户：封禁 | TenantOwner、TenantAdmin | `tenant.users.ban/unban` | NDataTable |
| `users_detail` | `/users/detail/:usr` | 用户授权记录、撤销 | 同上 | `tenant.users.authorizations.revoke` | NDataTable |
| `search` | `/search` | 租户内检索（apps / orgs / versions） | 全部 | — | NTabs + NList |
| `analytics` | `/analytics` | 统计（按宿主 / 小程序下钻，导出 CSV） | 全部 | `tenant.analytics.export` | echarts、NDatePicker、ExportTaskDrawer |
| `audit` | `/audit` | 审计列表 / 导出 | 全部 | `tenant.audit.export` | NDataTable、JsonViewer |
| `settings` | `/settings` | tab：general / review-mode / locales / branding / domains / auth-policy / i18n / notify；auth-policy tab 读写 `tenant.auth_policy.get/update`（`disabled_scopes[]`、`force_mfa_roles[]`、`user_source_default`），其余 tab 读 `tenant.settings.get`、写 `tenant.settings.update`（提交体**不含** `auth_policy` 字段，避免两个写入口）；i18n tab 用 `tenant.i18n_overrides.list/put/delete`；domains tab 仅 TenantOwner | TenantOwner、TenantAdmin | `tenant.settings.update`、`tenant.auth_policy.update`、`tenant.domains.create/verify/delete`、`tenant.i18n_overrides.put/delete` | NTabs、NColorPicker、NUpload（Logo） |
| `featured` | `/featured` | 推荐位：按 slot（可选限定宿主）拖拽排序 items | TenantOwner、TenantAdmin | `tenant.featured.set` | NDataTable、`vue-draggable-plus`、NSelect（宿主） |
| `members` | `/members` | 租户成员与角色 | TenantOwner、TenantAdmin | `tenant.members.add/change_role/remove` | NDataTable、NSelect |
| `usage` | `/usage` | 配额用量 | TenantOwner、TenantAdmin | — | NProgress |

### 6.3 operations（`apps/operations`）

| key | path | 页面 | 角色 | 按钮码 | 组件 / store |
|---|---|---|---|---|---|
| `login` | `/login/:module(pwd-login\|totp)?` | 登录（MFA 强制，无注册） | — | `auth.login` | |
| `home` | `/home` | 全局看板：租户数、小程序数、待复核、平台 DAU 趋势、后端健康卡 | 全部 | — | echarts、NStatistic |
| `tenants` | `/tenants` | 租户列表 / 开通 `[搬: api/tenant.rs]` | PlatformAdmin、PlatformFinance、PlatformAuditor、PlatformSecurity | `admin.tenants.create/update/suspend/unsuspend/tombstone`、`admin.tenants.plan.set` | NDataTable、ConfirmReasonDialog（第二审批） |
| `tenants_detail` | `/tenants/detail/:tnt` | 租户详情：套餐配额、域名、成员、用量、审计 | 同上 | 同上 | NTabs |
| `tenant-applications` | `/tenant-applications` | 官网申请审批 | PlatformAdmin | `admin.tenant_applications.decide` | NDataTable |
| `plans` | `/plans` | 套餐模板 | PlatformAdmin、PlatformFinance | `admin.plans.create/update/delete` | NForm（13 项配额） |
| `domains` | `/domains` | 自定义域名与证书 | PlatformOps | `admin.domains.activate` | NDataTable |
| `reviews` | `/reviews` | 平台复核队列（`stage=platform`） | PlatformReviewer、PlatformAdmin | `admin.reviews.claim/release/decide` | 同 tenant §7.2，含"抽审"标签 |
| `reviews_detail` | `/reviews/detail/:id` | 复核工作台 | 同上 | 同上 | |
| `apps` | `/apps` | 跨租户小程序（`X-Tenant-Id` 可选） | PlatformAdmin、PlatformSecurity、PlatformReviewer、PlatformAuditor | `admin.apps.force_offline/restore/suspend` | NDataTable + 租户切换器 |
| `developer-orgs` | `/developer-orgs` | 跨租户开发者组织 | PlatformAdmin、PlatformSecurity | `admin.developer_orgs.suspend/unsuspend` | |
| `users` | `/users` | 控制台账号 `[搬: admin_impl/admin_users.rs]` | PlatformAdmin | `admin.users.create/update/disable/enable/reset_password` | NDataTable、NForm |
| `access_roles` | `/access/roles` | 角色 `[搬: api/casbin.rs]` | PlatformAdmin | `admin.roles.create/update/delete/assign/unassign` | NDataTable、NTransfer（分配用户） |
| `access_policies` | `/access/policies` | Casbin 策略 | PlatformAdmin | `admin.policies.create/delete` | NDataTable、NCode |
| `access_menus` | `/access/menus` | 菜单与同步 `[搬: api/menu.rs]` | PlatformAdmin | `admin.menus.create/update/delete`、`admin.menus.sync_policies` | NTree、拖拽 `vue-draggable-plus` |
| `oauth_scopes` | `/oauth/scopes` | scope 目录 | PlatformAdmin | `admin.scopes.*` | |
| `oauth_keys` | `/oauth/keys` | 签名密钥 / JWKS 轮换 | PlatformOps | `admin.signing_keys.rotate` | ConfirmReasonDialog（紧急轮换第二审批） |
| `search-ops` | `/search-ops` | 索引列表、重建、健康 | PlatformOps | `admin.search.indexes.rebuild` | NDataTable、NProgress |
| `analytics-ops` | `/analytics-ops` | 分析后端、切换、补数 | PlatformOps | `admin.analytics.backend.switch/backfill` | |
| `analytics` | `/analytics` | 全平台 / 按租户看板 | PlatformAdmin、PlatformAuditor、PlatformFinance | — | echarts |
| `i18n` | `/i18n` | 后端词条热更新 | PlatformAdmin | `admin.i18n.messages.*` | NDataTable 可编辑单元格 |
| `approvals` | `/approvals` | 双人审批队列 | 对应角色 | `admin.approvals.approve/reject` | NDataTable；本人发起的行按钮禁用并标 `requested_by = me` |
| `audit` | `/audit` | 全平台审计 | PlatformAuditor、PlatformAdmin、PlatformSecurity | `admin.audit.export` | |
| `notify-templates` | `/notify-templates` | 通知模板 | PlatformAdmin | `admin.notifications.templates.*` | NForm + 预览 |
| `system` | `/system` | 健康、指标、`platform_settings` `[搬: monitoring/]` | PlatformOps | `admin.system.settings` | NDescriptions、NAlert |

### 6.4 website（`apps/website`，全部 `constant: true`，blank 布局）

| key | path | 页面 | 接口 |
|---|---|---|---|
| `home` | `/` | 价值主张、三端截图、租户开通三步、开发者接入三步 | — |
| `pricing` | `/pricing` | 套餐对比（D 节表格，静态） | — |
| `apply` | `/apply` | 租户申请表单 + 验证码 | `public.tenant_applications.create` |
| `announcements` | `/announcements` | 公告列表 | `public.announcements.list` |
| `docs` | `/docs/*` | VitePress 独立构建产物，由 Nginx 挂到 `/docs/`（不在 Vue 路由内） | — |
| `account_authorizations` | `/account/authorizations` | 我的授权 H5（§7.6） | `open.authorizations.list/revoke`、`open.users.me` |
| `404` | | `[搬]` | |

### 6.5 读方法映射（query 方法 → 页面；用于 §6 读权限门控与 CI 覆盖检查）

| app | 方法 ID | 页面 / 组件 |
|---|---|---|
| developer | `dev.orgs.list`、`dev.orgs.get`、`dev.members.list`、`dev.usage.get` | `orgs`、`orgs_detail`、`home` 配额卡 |
| developer | `dev.apps.list`、`dev.apps.get`、`dev.apps.host_bindings.list`、`dev.oauth_client.get`、`dev.webhooks.deliveries.list`、`dev.authorizations.stats`、`dev.authorizations.list`、`dev.files.list`、`dev.analytics.query` | `apps`、`apps_detail` 各 tab |
| developer | `dev.versions.list`、`dev.versions.get`、`dev.reviews.get`、`dev.releases.list`、`dev.search` | `apps_detail?tab=versions/reviews/releases`、`versions_detail`、`search` |
| developer | `dev.inbox.list` | `GlobalInbox` |
| tenant | `tenant.dashboard.get`、`tenant.usage.get`、`tenant.analytics.query` | `home`、`usage`、`analytics` |
| tenant | `tenant.host_apps.list`、`tenant.host_apps.get`、`tenant.host_apps.keys.list`、`tenant.host_bindings.list` | `host-apps`、`host-apps_detail`、`host-bindings` |
| tenant | `tenant.developer_orgs.list`、`tenant.developer_orgs.get`、`tenant.apps.list`、`tenant.apps.get` | `developer-orgs*`、`apps*` |
| tenant | `tenant.reviews.list`、`tenant.reviews.get`、`tenant.review_templates.list`、`tenant.review_templates.get` | `reviews*`、`review-templates`（`tenant.review_templates.list/get` 已对 TenantReviewer 开放） |
| tenant | `tenant.users.list`、`tenant.users.get`、`tenant.users.authorizations.list` | `users*` |
| tenant | `tenant.settings.get`、`tenant.auth_policy.get`、`tenant.i18n_overrides.list`、`tenant.featured.list`、`tenant.members.list` | `settings`、`featured`、`members`；登录后覆盖词条加载见 §4 |
| tenant | `tenant.search`、`tenant.audit.list`、`tenant.inbox.list` | `search`、`audit`、`GlobalInbox` |
| operations | `admin.tenants.list`、`admin.tenants.get`、`admin.tenant_applications.list`、`admin.plans.list`、`admin.domains.list` | `tenants*`、`tenant-applications`、`plans`、`domains` |
| operations | `admin.reviews.list`、`admin.apps.list`、`admin.apps.get`、`admin.developer_orgs.list` | `reviews*`、`apps`、`developer-orgs` |
| operations | `admin.users.list`、`admin.users.get`、`admin.roles.list`、`admin.policies.list`、`admin.menus.list` | `users`、`access_*` |
| operations | `admin.scopes.list`、`admin.signing_keys.list`、`admin.search.indexes.list`、`admin.search.indexes.health`、`admin.analytics.backend.get`、`admin.analytics.query` | `oauth_*`、`search-ops`、`analytics-ops`、`analytics` |
| operations | `admin.i18n.messages.list`、`admin.approvals.list`、`admin.audit.list`、`admin.system.health`、`admin.system.metrics`、`admin.notifications.templates.list`、`admin.inbox.list` | `i18n`、`approvals`、`audit`、`system`、`notify-templates`、`GlobalInbox` |

`admin.*.*` 的 CRUD 通配（`admin.plans.*` 等）按 `list/get/create/update/delete` 展开，与 `product/user-stories.md` 附录 A 规则 1 一致。CI 任务 `scripts/check-route-methods.mjs` 断言：catalog 中每个 `dev.*` / `tenant.*` / `admin.*` 方法 ID 至少出现在 §6 按钮码列或本表一次。

## 7. 关键页面规格

### 7.1 版本上传（developer `versions_upload`，`modules/upload-form.vue`）

两条路径，按包大小**确定性选择**：包 ≤ 20 MB → `dev.versions.upload`（单请求 multipart：`package` zip + 表单字段，`request_id` 作为表单字段）；包 > 20 MB（企业套餐总包上限可达 40 MB）→ 分片：`dev.versions.upload_sessions.create` → 按 `parts[{n,url}]` PUT → `dev.versions.upload_sessions.complete{etags[]}`，用户取消或放弃续传时 `dev.versions.upload_sessions.abort`（复用 `state-machines.md` §9 `upload_session`）。两条路径的响应同为 `{version_ref, state:'validating'}`。

| 区块 | 规格 |
|---|---|
| 入口 | `apps_detail?tab=versions` 的"上传版本"按钮（`hasAuth('dev.versions.upload')`），小程序 `state ∈ {draft, active}` 才可用 |
| 选择包 | NUpload `accept=".zip"`，`:max=1`，`:default-upload="false"`；前端预检：扩展名、大小 ≤ 套餐 `max_total_pkg_mb`（当前用户有 `dev.usage.get`〔Admin+〕时取其值，否则只校验 ≤ 40 MB 平台硬上限，以服务端 3101 为准）、用 `JSZip` 在浏览器内只读目录列表，检查 `main/app-config.json`、`main/logic.js` 是否存在、`project.config.json.appid === app_id \|\| app_alias`；任一失败显示 NAlert 并禁用提交（服务端仍是权威） |
| 表单 | `version_name`（semver，必填）、`release_notes`（NInput textarea，≤ 2000 字）、`declared_capabilities[]`（NCheckboxGroup，选项来自 `miniapp.capabilities` 已批准 + 可申请）、`declared_scopes[]`（NSelect multiple，来自 scope 目录） |
| 上传进度 | 单请求：`onUploadProgress` → NProgress（百分比 + 速率）；分片路径：片大小取响应 `part_size`，并发 3，`parts[].url` PUT，失败片指数退避 3 次；页面刷新后从 `useUploadSessionStore`（`localStg`）恢复未完成会话（24h 内，`upload_session.expires_at`），恢复前要求重新选择同一文件并比对 `sha256`，不一致则 `abort` 后重新开始 |
| 提交后 | 响应 `{version_ref, state:'validating'}` → 跳 `versions_detail`，页面轮询 `dev.versions.get`（2s，最多 60 次）直到 `state ∈ {dev, invalid}`；轮询期间顶部 NAlert"校验中" |
| 校验报告 | `scan_report` 渲染为 NCollapse：结构检查 / appId / 大小（主包与各分包 NProgress 对比套餐上限）/ 静态扫描（NDataTable：规则、文件、行、严重度）；`invalid` 时 `details.violations[]` 置顶红色，并给"重新上传"按钮 |
| 错误 | `3100 PackageInvalid`（显示 violations）、`3101 PackageTooLarge`、`3102 PackageAppIdMismatch`、`3105 PackageScanFailed`、`1304 TenantQuotaExceeded`（显示 `details.quota`）、`1603 FileUploadIncomplete`（分片路径，提示续传） |

### 7.2 审核队列与工作台（tenant `reviews` / `reviews_detail`；ops 同构，`stage=platform`）

| 区块 | 规格 |
|---|---|
| 队列 | NDataTable，列：小程序、版本、提交人、提交时间、`due_at` 倒计时（NCountdown，过期标红 `expired`）、状态（pending / claimed + 领取人头像）、是否抽审（ops）。筛选 `state`、关键字；默认 `created_at DESC`。行操作：**领取**（`pending` 且 `hasAuth('tenant.reviews.claim')`）、**释放**（`claimed_by = me` 或 Admin）、**进入** |
| 自审拦截 | 行内 `submitted_by === me` 时领取按钮禁用，title "不能审核本人提交（3202）" |
| 工作台左栏 | 版本信息（NDescriptions）、校验报告（复用 §7.1 组件）、包结构 NTree、声明能力 / scope 与小程序已批准集合的差异（NTag 高亮新增项）、历史审核 NTimeline（`dev.reviews.get` 同形数据） |
| 工作台右栏 | 审核模板 checklist（`tenant.review_templates.list` 取 `is_default` 模板，可切换；NCheckbox 列表，`required` 项必须勾选）；裁决 NRadioGroup `approve / reject`；`reason`（reject 必填，至少 10 字，前端最多输入 500 字，最短长度遵循 [审核服务详设](../services/mp-review.md#5-领取--释放--裁决)）；`expected_revision` 隐藏字段 |
| 领取状态 | 未领取时右栏整体禁用并提示"先领取"（`3204 ReviewNotClaimed`）；他人领取时显示领取人与 2h 自动释放倒计时 |
| 提交 | `tenant.reviews.decide`；成功 toast，队列 query 失效；`3201 ReviewAlreadyDecided` → 刷新并只读；`3901` → 冲突态；approve 后若进入平台复核显示"已转平台复核（抽审命中）" |
| 实时窗（ops，可选） | `VITE_MP_REALTIME=Y` 时右上角 NDrawer 接 realtime 面，显示该租户审核员的实时领取 / 裁决事件；默认构建不含 |

### 7.3 发布面板（developer `apps_detail?tab=releases`，`modules/release-panel.vue`）

| 区块 | 规格 |
|---|---|
| 概要条 | stable 槽（版本名 / `version_code` / 上线时间）、candidate 槽（版本名 / ratio）、`listing`、`revision`；数据 `dev.releases.list` |
| 发布弹窗 | 选择 `approved` 版本（NSelect，只列 `state=approved`）；灰度比例 NSlider `0–100` step 5 + NInputNumber 联动，刻度 10/50/100；`ratio=100` 显示"全量：旧 stable 将被替代"；`note`；提交 `dev.releases.create {version_ref, ratio, note, expected_revision}`。门禁失败 `3300 ReleaseGateFailed` 在弹窗内列出 `details.gates[]`，每项带跳转（`host_binding` → host-bindings tab，`capabilities_approved` → credentials tab，`quota` → usage） |
| 调整比例 | candidate 行"调整比例"：NSlider 最小值 = 当前 ratio（`3303 RolloutRatioInvalid` 不能降低）；=100 时按钮文案"全量" |
| 回滚 | `hasAuth('dev.releases.rollback')`；ConfirmReasonDialog：目标版本 NSelect（默认上一个 `superseded` stable，列表来自 `dev.releases.list`）、显示"将铸造新 version_code"、输入小程序名二次确认；提交 `dev.releases.rollback {to_version_ref?}` |
| 上下架 | `dev.apps.delist/relist`，原因必填；`tenant_offline / platform_offline` 时按钮禁用并显示 `listing_reason` 与下架方 |
| 历史 | `release_event` NTimeline：created / rollout / rolled_back / superseded / delisted，含操作者、ratio、note、`version_code` |

### 7.4 OAuth 客户端配置（developer `apps_detail?tab=credentials`，`modules/oauth-client.vue`）

| 区块 | 规格 |
|---|---|
| 环境切换 | NRadioGroup `sandbox / production`（`?env=`），两套独立配置与 secret |
| AppSecret | 只显示 `created_at` 与掩码；"轮换"→ `dev.apps.secret.rotate`，SecretRevealModal（一次性，复制按钮，关闭需勾选"我已保存"） |
| OAuth 客户端 | `client_id` 只读；`token_endpoint_auth_method` NSelect（`client_secret_basic / client_secret_post / private_key_jwt`，`private_key_jwt` 需企业版 `auth_tier`，否则禁用并提示）；`jwks` NInput JSON（校验 kty/kid）；`redirect_uris[]` NDynamicInput（https 或自定义 scheme）；`allowed_domains{request,upload,download,socket}` 四组 NDynamicTags（域名正则，不允许 `*` 裸通配，允许 `*.example.com`）；`ip_allowlist[]`（CIDR）；提交 `dev.oauth_client.update` 带 `expected_revision` |
| client_secret | "轮换"→ `dev.oauth_client.secret.rotate?env=`，SecretRevealModal |
| Webhook | `webhook_url`（https）、`webhook_events[]` NCheckboxGroup（事件目录来自 `open.authorizations.webhook_events`）；"测试"→ `dev.oauth_client.webhook.test` 发 `ping`，结果 NResult（HTTP 状态、耗时、签名头示例）；投递记录 NDataTable（`dev.webhooks.deliveries.list`：event、状态、尝试次数、下一次重试），行操作"重投" `dev.webhooks.deliveries.redeliver` |
| scope | 已批准 scope NTag；申请新 scope → `dev.apps.capabilities.request`（随下一次审核确认，提示文案） |

### 7.5 租户看板（tenant `home`，`modules/*`）

`tenant.dashboard.get` 一次取汇总；趋势图走 `tenant.analytics.query`。

| 卡片 / 图 | 数据 | echarts |
|---|---|---|
| 顶部 NStatistic ×6 | 小程序数、待审数（点击 → `reviews`）、宿主 App 数、DAU、MAU、更新成功率 | — |
| DAU / MAU 趋势 | `metric=dau,mau&group_by=day`，NDatePicker 7 / 30 / 90 天（上限 = 套餐 `analytics_retention_days`） | line，`useEcharts` `[搬]` |
| 按宿主 App 启动 | `metric=launches&group_by=host_app` | bar |
| 版本分布 | `metric=version_distribution` | pie（饼图 `[搬: views/home/modules/pie-chart.vue]`） |
| 更新漏斗 | `metric=update_funnel`（manifest → download → ready → launch） | funnel |
| 配额用量 | `tenant.usage.get` | NProgress 列表，> 80% 黄、> 95% 红 |

`3600 AnalyticsDisabled` → 卡片显示"统计未开启（套餐）"；`3601` → 内联错误 + 重试，保留上次数据。

### 7.6 我的授权 H5（website `account_authorizations`，blank 布局）

- 加载方式：只经 `MPAuth.openAuthorizations`（`sdk/ext-bridge-protocol.md` §6）进入：SDK UI Kit 在宿主 WebView 打开 `https://www.example.com/account/authorizations?lang=`，并在页面脚本执行前注入 `window.__mp = { token, sessionExpired() }`，`token` 为当前小程序的 SDK 用户 token（`oauth.token.device` 签发，`aud=<app_id>.sdk`，scope 含 `openid`）；`open.authorizations.list` 按 token 的用户返回该用户在本租户的全部授权。无 `window.__mp`（浏览器直开）时显示"请在宿主 App 内打开"，不做口令登录，页面不做 PKCE。
- 请求：`@sa/axios` 实例指向 `VITE_OTHER_SERVICE_BASE_URL.open`，`Authorization: Bearer <token>`；`open.users.me` 取昵称头像（`oauth.session.me` 需设备会话，H5 不持有）；`open.authorizations.list` 渲染列表（小程序图标、名称、已授 scope、授权时间）；每项"撤销"→ ConfirmReasonDialog（不需原因，只确认）→ `open.authorizations.revoke`。
- 视觉：移动端优先，单列，`max-width: 640px`，NList + NThing，按钮 ≥ 44px 触达；`prefers-color-scheme` 跟随系统；`lang` 查询参数决定 locale。
- 错误：`3414 OAuthTokenRevoked / 1102` → 提示"会话失效，请重新登录"并调用注入的 `window.__mp.sessionExpired()` 通知 SDK 刷新或重新授权；无网络 → 只读缓存列表 + 横幅。

## 8. 状态管理（Pinia）

`[搬: src/store/modules/{app,theme,tab,route,auth}]` 原样。新增（`packages/shared/src/stores/`，各 app 按需注册）：

| store | 字段 | 持久化 | 使用方 |
|---|---|---|---|
| `useOrgStore` | `orgs[]`（来自 user_info）、`currentOrgRef`、`usage` | `localStg.currentOrg` | developer；切换时 `routeStore.resetRouteCache()`，列表 query 失效 |
| `useOpsTenantStore` | `tenantRef \| null`、`tenantName` | `localStg.opsTenant` | operations；写 `X-Tenant-Id` |
| `useBrandingStore` | `tenantRef, name, logoUrl, primaryColor, locales[], authIssuer` | `sessionStorage` | tenant（§10） |
| `useUploadSessionStore` | `sessions{appRef → {session_ref, parts[], done[]}}` | `localStg` | developer 分片续传 |
| `useApprovalStore` | `pending[]`（本人发起、待第二审批的 `approval_id`） | 内存 | operations；R4 每 15 s 轮询 `admin.approvals.list`（`page_size=200`），在客户端按 `approval_id` 匹配状态（catalog 未定义过滤参数，不传 `mine`） |

三个控制台在启动时注册现有的 SDK 加载函数。页面从 `@mp/console-sdk-adapter/vue` 导入 `useSdk`、`useList` 和 `useMutation`，将服务端数据保存在当前 Vue 作用域的 `shallowRef` 中。作用域销毁时取消请求和轮询。刷新失败保留上一次读取结果，限流余量低于 10% 时轮询间隔翻倍，并遵循服务端返回的 `Retry-After`。

租户控制台收件箱按以下方式读取列表。

```ts
const inbox = useList((api, options) => api.inbox.list(undefined, options), {
  sdk: useSdk('tenant'),
  pollMs: 15_000
});
```

运营控制台的签名密钥轮换使用当前会话的按钮权限和独立的请求 ID。

```ts
const rotation = useMutation((api, body: undefined, options) => api.signingKeys.rotate(body, options), {
  sdk: useSdk('ops'),
  permission: PERM.admin.signingKeys.rotate
});
const result = await rotation.run(undefined);
```

提交期间重复点击复用同一 Promise 和 `request_id`。网络中断后，由用户手动重试原请求并传入之前的 `request_id`。收到 `3901` 时，页面可读取冲突信息。收到 `3902` 时，若当前运营会话拥有 `admin.approvals.list`，每 15 秒读取审批列表并按 `approval_id` 跨页匹配，直到审批执行、驳回或过期。待审批期间继续复用原提交结果。

## 9. i18n

- 三个控制台的 Vue I18n 配置调用 `@mp/web-locales` 的 `createConsoleMessages`。公共词条集中维护，控制台按独立路由集合取词。NaiveUI 使用对应的组件与日期语言包，包括 `jaJP` 和 `dateJaJP`。官网从 `@mp/web-locales/website` 读取当前路由的标题与导航文案，页面导航保留用户选定的语言。
- 命名空间：`route.<key>`（菜单）、`page.<module>.<field>`（页面）、`common.*` `[搬]`、`labels.<enum>.<value>`（状态枚举，如 `labels.version_state.tenant_review`，枚举值不得直出）、`error.<key>`（与 `error-codes.md` i18n key 同名，CI 校验词典全部码存在于三种语言；SDK 本地 9000–9099 码的 `sdk.*` key 同样纳入）、`perm.<methodId>`（按钮名与门控原因）。
- `scripts/gen-sdk.mjs` 从错误码目录、SDK 本地错误表和 API catalog 生成必需的词条键。页面通过 `translateError(errorKey)` 渲染公开错误文案，未知错误键回退至当前语言的 `error.general`。可直接使用 `$t('labels.version_state.tenant_review')` 和 `$t('perm.admin.signing_keys.rotate')` 读取状态与权限标签。
- 租户覆盖：`auth.user_info` 返回 ETag，`tenant.i18n_overrides.list?locale=` 返回 `{locale, etag, messages}`。例如 `messages` 中的 `page.login.common.signIn` 只能替换同名的内置文本。每次从内置词条重新应用 `page.*` 和 `labels.*` 覆盖，退出或切换账号时恢复内置词条。切换语言会取消上一语言的请求。缓存使用词条响应里的 ETag，确保修订与词条来自同一读取快照。
- 语言按 `?lang=`、`userInfo.locale`、浏览器首个受支持语言、租户默认语言和 `zh-CN` 的顺序确定。控制台认证链在返回资料时已将租户默认语言纳入服务端协商。手动切换写入页面的 `lang` 参数，登录跳转和站内导航保留显式语言。切换会同步文档标题、菜单、标签页和日期格式。

## 10. 租户品牌注入（tenant）

1. `main.ts` 在 `setupStore` 之后、`setupRouter` 之前用 `@sa/axios` 请求 `GET /api/v1/public/tenant-branding?domain=${location.hostname}`。品牌响应包含签名 Logo 链接，HTTP 遵循平台的 `no-store`，服务端在 Redis 缓存成功结果 5 分钟。请求失败三次时使用默认品牌并显示警告条，登录可以继续。
2. `useBrandingStore` 提供品牌名、主色及 Logo。主题按主色派生 NaiveUI 组件颜色，登录标题及主按钮文字按背景选择达到 4.5:1 的颜色。浏览器标题使用品牌名，登录页、侧栏和 favicon 使用同一个签名 Logo 链接。
3. `locales[]` 的首项是租户默认语言，切换器只显示品牌允许的语言。企业租户返回活动的 `auth_issuer` 时，口令登录页展示单点登录入口。
4. 品牌接口返回 `1300` 时显示「域名未绑定租户」，路由初始化跳过会话请求。

## 11. 错误 / 空 / 加载 / 冲突状态（`packages/shared` 组件，禁止页面自造）

| 状态 | 触发 | 组件 / 表现 |
|---|---|---|
| loading | 首次请求 | `AsyncBoundary`：NSkeleton（表格 5 行 / 卡片）；> 300 ms 才显示；`aria-busy` |
| empty | 总数 0 且无筛选 | `EmptyState`（NEmpty + 主动作，受 `hasAuth` 门控） |
| no-results | 有筛选且 0 | 显示当前条件 + "清除筛选" |
| error（可重试） | `1003 / 1005 / 3501 / 3601` | 内联 NAlert + 重试；保留上次数据（stale 标记）；显示 `request_id` |
| error（不可重试） | 其余 4xx | NAlert，文案 `error.<key>`，`details` 按码渲染（`1001` 的 `fields[]` 映射回表单项） |
| 403 | 路由 `meta.roles` 不满足或 `1103` | `[搬: views/_builtin/403]`，附所需角色说明 |
| 404 | 未知路由 / `1002 / 3000 / 3104` | `[搬: views/_builtin/404]`；详情 404 不泄露资源是否在其他组织 |
| conflict | `3901` | 表单保留输入，NAlert "已被他人修改（current_revision）"，按钮"查看最新"→ 刷新数据并重新填充 `expected_revision` |
| pending-approval | `3902` | NResult info "已登记，待第二审批（approval_id）"，operations 顶栏 badge |
| quota | `1304 / 3700 / 3701` | NAlert warning，显示 `details.quota{name,limit,used}` + 链接 `usage` |
| rate-limited | `1005` | NAlert + `Retry-After` 倒计时，按钮禁用至到期 |
| offline | `navigator.onLine=false` | 顶部横幅，所有 mutation 按钮禁用 |
| secret-reveal | 密钥仅一次 | `SecretRevealModal`：`maskClosable=false`，复制后才能关闭 |

列表页从 `@mp/web-shared/async-state` 导入 `AsyncBoundary` 和 `EmptyState`。用 `hasData` 表示已有成功响应，即使响应为零条；把当前筛选条件传入 `filters`，通过 `clear-filters` 清除。空态主动作通过 `action.permission` 和当前会话的 `hasAuth` 门控。

```vue
<AsyncBoundary
  :locale="locale"
  :loading="loading"
  :has-data="data !== null"
  :error="error ?? undefined"
  :translate-error="translateError"
  @retry="refresh"
>
  <EmptyState v-if="data?.items.length === 0" :locale="locale" :filters="activeFilters" @clear-filters="resetFilters" />
  <ResultsTable v-else :rows="data?.items ?? []" />
</AsyncBoundary>
```

表单可直接使用 `ConsoleErrorState`。传入当前语言和 `translateError(errorKey)` 读取错误词条，通过 `details` 插槽把 `1001` 的 `fields[]` 回填表单。`view-latest` 事件由页面读取最新修订并更新 `expected_revision`，保留已输入字段。写操作进入 `awaiting_approval` 时，用 `PendingApprovalState` 显示审批 ID。普通写按钮绑定 `useMutation().disabled`，高风险 `GatedButton` 自动跟随浏览器在线状态。三个控制台在应用顶层显示 `OfflineBanner`。

`scripts/gen-sdk.mjs` 根据 catalog 请求载荷生成 `@mp/web-shared` 的 `rules`。使用 `rules[PERM.auth.register]` 获取 Naive UI `FormRules` 并传给 `NForm` 的 `rules` 属性。生成器读取声明的必填、类型、长度、范围和正则约束，支持对象字段与数组元素。标记为 `x-loose` 的方法提供空规则。提交按钮以 `loading` 防重，服务端 `1001` 的 `details.fields[]` 回填表单错误。 [规则生成器](../../../scripts/contract/gen-form-rules.mjs)

## 12. 可访问性与响应式

- WCAG 2.1 AA：对比度 ≥ 4.5:1（主题色校验脚本检查租户 `primary_color` 与白 / 黑文字对比，不达标自动选深 / 浅文字）；全部交互可键盘完成；NModal / NDrawer 焦点陷阱与归还（NaiveUI 自带 `trap-focus`）；状态不只用颜色（`StatusBadge` 带文字 + 图标）；toast 区域 `aria-live="polite"`；`prefers-reduced-motion` 关闭页面过渡（`themeStore.page.animate=false`）。
- 断点：soybean `app.isMobile`（< 768 px）`[搬]`：侧栏变抽屉；NDataTable `scroll-x` + 列优先级（`responsive: 'hide-sm'` 自定义列属性）；详情页 tab 在移动端变 NSelect；发布面板的 NSlider 在移动端仅保留 NInputNumber。
- 控制台最小支持 1280 px 桌面与 768 px 平板；账户 H5 支持 360 px。
- CI：`@axe-core/playwright` 对 §6 每个路由零 serious / critical。

## 13. 构建、部署、测试

### 13.1 构建

- `pnpm -r --filter './apps/*' build`（`vp build --mode prod` `[搬]`），产物 `apps/<x>/dist`；`VITE_SOURCE_MAP=N`；wasm（`@mp/console-sdk/wasm/mp_console_{dev,tenant,ops}_bg.wasm`，每个 app 只打包自己面的一份，`sdk/console-sdk.md` §9）作为静态资源随 app 打包，`import()` 延迟加载，首屏不阻塞；`VITE_AUTOMATICALLY_DETECT_UPDATE=Y` `[搬]` 保留。
- 契约版本：三个控制台在入口 HTML 写入 `contract_release_id`。发布构建调用 `node scripts/contract/release-id.mjs`，也可由发布任务向服务端和前端传入同一个 `MP_CONTRACT_RELEASE_ID`。本地开发使用服务端的默认形式 `dev-<contract_hash>`。界面挂载后匿名读取同源 `GET /api/v1/version`，有效的版本值不一致时显示“控制台版本过旧”横幅。读取期间和失败后可以继续登录与使用控制台。
- 官网通过 `@sa/axios` 从同源 `/api/v1/public/locales` 获取可用语言，目录请求失败时使用内置语言。公告页读取 `/api/v1/public/announcements`，按页展示发布时间及可展开的正文。开发和预览可用 `MP_PUBLIC_API_UPSTREAM` 指向本地 API。
- 官网 `pnpm --filter @mp/website build` 先构建 Vue 应用到 `dist/`，再构建 VitePress 到 `dist/docs/`。`pnpm --filter @mp/website docs:build` 可单独更新文档子目录。

### 13.2 Nginx（每个 app 一个 server，`deploy/nginx/<app>.conf` `[新]`）

```nginx
server {
  listen 443 ssl http2; server_name console.example.com *.console.example.com;   # tenant：通配 + 自定义域名由 ACME 追加
  root /srv/web/tenant; index index.html;
  location / { try_files $uri $uri/ /index.html; add_header Cache-Control "no-cache"; }
  location /assets/ { add_header Cache-Control "public, max-age=31536000, immutable"; }
  location ~* \.wasm$ { types { application/wasm wasm; } add_header Cache-Control "public, max-age=31536000, immutable"; }
  location /api/ { proxy_pass http://mp-server:8080; proxy_set_header X-Forwarded-Host $host; }   # 同源，避免 CORS；也可直连 api.example.com
  add_header Strict-Transport-Security "max-age=63072000; includeSubDomains" always;
  add_header X-Content-Type-Options nosniff always;
  add_header Content-Security-Policy "default-src 'self'; script-src 'self' 'wasm-unsafe-eval'; img-src 'self' data: https:; connect-src 'self' https://api.example.com; style-src 'self' 'unsafe-inline'; frame-src https://www.example.com" always;
}
```

- 控制台业务接口直连独立 API 域名时，控制台域名仍代理 `/api/v1/version` 到同一套 API 服务。本地开发由 Vite 将同一请求转发到当前管理面的网关。
- operations 额外 `allow <企业网段>; deny all;`。
- website 的 `/docs/` 指向 VitePress 产物，`/account/authorizations` 允许 `frame-ancestors 'none'`（只在宿主 WebView 顶层打开）。

### 13.3 测试

从仓库根目录运行 `node web/e2e/mock-server/index.mjs`，在 `127.0.0.1:8081` 启动独立模拟服务。可用 `MP_CONSOLE_MOCK_PORT` 指定端口。控制台的 `VITE_SERVICE_BASE_URL` 指向 `http://127.0.0.1:8081/api/v1/{dev,tenant,admin}` 中对应的地址，`VITE_OTHER_SERVICE_BASE_URL` 的 `public` 指向 `/api/v1/public`，并启用 `VITE_HTTP_PROXY=Y`。三个模拟账号分别为 `dev@fixture.invalid`、`tenant` 和 `ops`，共用测试口令 `console-mock-only`。`ops` 首次登录走 MFA 登记。 [启动入口](../../../web/e2e/mock-server/index.mjs)

模拟账号、令牌及登记状态在重启时重置。邮箱验证使用 `mock-email:<邮箱>`，密码重置接口返回模拟确认。`GET /api/v1/version` 返回与生产入口同形的版本对象。用 `node --test web/e2e/mock-server/server.test.mjs` 验证契约，用 `node --test web/e2e/mock-server/browser.mjs` 运行三面 Chrome 登录旅程。 [模拟服务验收](../../handoff/TASK-SNAPSHOT-2026-12-04-f8-console-mock.md)

G1 发布构建验收通过 `node --test web/e2e/frontend-release-smoke.mjs` 运行。脚本从 `web/` 执行四应用构建，使用各应用的 `dist` 运行 Chrome 启动检查，归档构建日志和四张截图。准备与真实登录验收相同的本地依赖。 [G1 评审记录](../../handoff/TASK-SNAPSHOT-2026-12-04-f8-frontend-g1.md)

| 层 | 工具 | 覆盖 |
|---|---|---|
| 单元 | vitest + `@vue/test-utils` | `menu-to-elegant` 适配器（后端菜单 fixture ↔ elegant 路由，含 `component` 补全）；`mapSdkError`（`error-codes.md` 全部码 → §11 状态分类，含 1102 静默登出、1200/1301/1303 弹窗登出、1100 不登出）；`hasAuth` / `gateReason`；`useOrgStore` 切换；上传预检（JSZip fixture：缺 `logic.js`、appid 不符、超限） |
| 组件 | vitest + jsdom | `AsyncBoundary` 各状态；`SecretRevealModal` 关闭守卫；`ReleasePanel` NSlider 下限；`ReviewWorkbench` 未领取禁用 |
| 契约 | vitest | `service/api/*` 只引用生成方法（AST 检查）；`locales` 三语 key 集合相等；`perm-codes.ts` 与 catalog 方法 ID 集合相等 |
| E2E | Playwright（`web/e2e`），对接 `mp-server` 测试实例 + 种子数据 | J01 开发者注册→建组织→登记小程序→上传→校验报告；J02 提交审核→租户领取→通过（抽审命中）→平台复核通过；J03 灰度 10%→50%→全量→回滚；J04 OAuth 客户端配置→轮换 secret→Webhook ping；J05 租户登记宿主→签发 Host Key→批准绑定；J06 租户品牌自定义域名启动；J07 ops 开通租户→设套餐→第二审批封禁；J08 我的授权 H5 列表与撤销；J09 `VITE_MP_UI_GATES=N` 测试构建下前端 `hasAuth` 恒真、服务端仍拒绝（`1103`）；J10 token 过期单飞刷新与重放 |
| a11y | `@axe-core/playwright` | §12 |
| 视觉 | Playwright 截图快照 | 登录页、看板、发布面板（light / dark） |

本地运行 `node --test web/e2e/console-permission-journey.mjs`，需要先构建控制台 SDK 的 TS 与 WASM 产物。用例以 `VITE_MP_SDK_WASM=Y` 启动三个控制台并接到回环模拟网关。授权菜单内的占位页在测试浏览器中挂载验收组件，复用应用提供的 SDK、`v-auth`、`GatedButton` 和 `useMutation`。每面覆盖有权和受限账号，验证已授权路由的侧栏导航、受限读请求、危险操作提示及写请求的 WASM 分派。 [本地验收脚本](../../../web/e2e/console-permission-journey.mjs)

真实登录验收复用上述控制台启动器。先构建控制台 SDK 的 TypeScript 与 WASM 产物，准备 Chrome、OpenSSL 及本机 Docker 镜像 `pgvector/pgvector:pg17` 与 `redis:7`，再从仓库根目录运行以下命令。

```sh
cargo build --locked -p mp-migrate
cargo build --locked -p mp-server --features diesel-backend,redis-cache,tenant-audit
node --test web/e2e/console-live-login.mjs
```

用例启动独立的 PostgreSQL 和 Redis 容器，执行核心迁移与 `seed console-demo`，再在本机用受限数据库账号启动 `mp-server`。所有连接走回环。Chromium 将播种回执中的租户域名解析到回环地址，使用仅在该进程中信任的临时证书访问 HTTPS 测试入口。租户页面由此加载实际品牌，Vite 上游由本地反向代理传递相同的域名。脚本通过真实页面提交密码及首次 MFA 验证，检查服务端菜单过滤和已认证 WASM 会话。开发者的组织角色从 `orgs[].my_role` 读取，租户与运营的角色和按钮码取自服务端资料。脚本退出时清理本次创建的服务和容器。 [真实登录验收](../../../web/e2e/console-live-login.mjs)

并行构建多个 feature 组合时，可通过 `MP_TEST_CONSOLE_SERVER_BIN` 与 `MP_TEST_CONSOLE_MIGRATE_BIN` 指定同一源码版本的两个验收二进制文件。

授权首页在测试浏览器中挂载普通按钮与危险按钮，比较真实种子账号的显隐、禁用与角色提示。通过头像菜单退出后，验收检查登录表单恢复、本地凭据删除以及服务端拒绝已撤销的访问令牌。要求 MFA 的账号再次提交密码进入 TOTP 挑战，测试等待验证码时间步更新后用已登记验证器完成登录，并验证服务端重新返回菜单。

同样的本地依赖可运行 `node --test web/e2e/console-live-security.mjs`。脚本先在临时目录构建租户控制台测试版，再验证 J09 的真实服务端权限拒绝、J10 的并发重放和两种登出行为。J10 在浏览器边界安排初始 `1101` 的到达顺序，刷新与重放发往真实 F3 API。服务端令牌到期边界由 `console_chain_order_test` 的固定时钟场景单独验证。 [安全旅程脚本](../../../web/e2e/console-live-security.mjs)

G4 安全用例验证真实 `1100` 与 `1203` 仍保留会话，真实 `1102` 静默退出，租户暂停和待启用返回 `1301`、`1303` 并各显示一个确认弹窗。真实账号停用触发数据库会话吊销，旧会话返回 `1102`，重新登录返回 `1200`。测试另在浏览器边界供应已认证请求的 `1200`，验证兼容弹窗确认路径。 [G4 验收](../../handoff/TASK-SNAPSHOT-2026-12-04-f8-console-g4.md)

使用同一套真实登录依赖，在仓库根目录运行 `node --test web/e2e/console-live-accessibility.mjs`。脚本构建三面应用，在 1280 × 900 和 768 × 900 视口检查登录页及完成真实认证后的首页。Axe 扫描整页，发现 serious 或 critical 问题时测试失败。JSON 报告默认写入 `output/console-accessibility.json`，可通过 `MP_TEST_CONSOLE_A11Y_REPORT` 指定路径。 [无障碍验收脚本](../../../web/e2e/console-live-accessibility.mjs)

使用 `node --test web/e2e/console-performance.mjs` 对三个发布构建各执行三次冷启动测量。报告记录登录首屏、首次认证操作加载 WASM 的耗时以及静态发布产物的字节数。 [性能基线和测量方法](performance-baseline.md)

门禁：PR 必须 `typecheck`、`lint`、单元 + 契约测试绿；E2E 每日与发布前跑。
