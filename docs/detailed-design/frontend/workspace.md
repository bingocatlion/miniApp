# 控制台工作区

`web/` 使用 pnpm 12.10.1，Node 版本与 Vite Plus 及依赖检查工具的要求一致。仓库根目录继续以自己的锁文件管理 SDK、契约生成器和独立 Web IM。控制台工作区通过 `link:` 接入 `sdk/console-sdk`，两边分别安装依赖。

七个 `@sa/*` 包来自 Soybean Admin v2.3.0 提交 `d2dfefd757e37d8d6077ea1cea6181fb628d6097` 的同名 `packages/` 目录。Vue 和 UnoCSS 的包依赖在各自的清单中声明。包使用 `web/tsconfig.json` 的 TypeScript 基线，应用可以在自己的配置中扩展。Soybean 的 MIT 授权文本随源码保留。 [Soybean 授权](../../../web/LICENSE.soybean-admin)

在 `web/` 运行 `pnpm install --frozen-lockfile` 和 `pnpm -r typecheck`。仓库根目录的 SDK 和契约检查继续从根锁文件安装。各应用的构建、启动和路由清单由后续任务分别验收。 [控制台设计](consoles.md)

## 开发者控制台骨架

`web/apps/developer` 移植同一提交的 Vue 入口、布局、路由生成器和构建插件。开发模式仅监听回环地址，请求代理指向本地开发者 API。生产模式地址和界面层开关由应用的 Vite 环境变量声明。Vite Plus 1.1.0 的 Node 运行版本由应用清单固定为 `^22.18.0 || ^24.11.0 || >=26.0.0`。

登录页、错误页与 iframe 常量路由由本地生成的路由表注册。匿名打开登录页或错误页时无需访问 API。工作台保留空壳供后续任务接入，登录传输、MFA 和动态授权菜单按 F8 的适配层与认证任务接通。 [登录和路由设计](consoles.md#5-路由elegant-router--动态菜单)

## 租户与运营控制台骨架

租户和运营控制台沿用同一份已验证的 Vue 骨架，各自维护应用入口、路由生成物及环境配置。租户面使用 `tenant`、`/api/v1/tenant` 和 `MP_TNT_`，运营面使用 `ops`、`/api/v1/admin` 和 `MP_OPS_`。从 `web/` 分别运行 `pnpm -F tenant dev` 和 `pnpm -F operations dev`，对应回环端口 `9528` 和 `9529`，可与端口 `9527` 的开发者控制台同时启动。

租户品牌开关在环境中启用，品牌加载由 F8 9.1 接入。运营实时开关用于开发配置，生产构建默认关闭。匿名登录、错误路由和登录图标从本地加载。会话和语言以本应用的存储前缀读写。 [控制台环境变量](consoles.md)

## 官网骨架

`web/apps/website` 使用 Vue、Vue Router 和 Vite Plus。官网的六个页面在本地静态路由表中注册，共用仅渲染页面内容的 BlankLayout。首页链接到四个业务入口，未知路径显示 404 页面。托管时依照详细设计的历史模式配置，在直接访问页面路径时回退到 `index.html`。 [官网路由与部署设计](consoles.md)

从 `web/` 运行 `pnpm -F @mp/website dev` 或 `pnpm -F @mp/website build`。官网可匿名启动，通过同源公开接口加载语言和公告。生产产物包含 `dist/docs/` 下的独立 VitePress 文档站，首页无需请求 WASM。

## 共享包与依赖方向

`@mp/console-sdk-adapter` 通过相对 `link:` 引用仓库中的 `sdk/console-sdk`。`@mp/web-shared` 对外提供现有生成权限码，`@mp/web-locales` 为后续共享词条保留入口。SDK 在根工作区构建，控制台依赖在 `web/` 安装。

控制台依赖检查使用各应用自己的 TypeScript 配置，覆盖 Vue 单文件组件、静态和动态导入以及只导入类型的依赖。四个应用之间禁止互相导入，复用包禁止反向引用应用。独立 Web IM 的源码由其工作流处理。CI 运行 `pnpm --dir web check:dependencies`，并用隔离的测试工作区验证规则能拒绝跨应用引用。 [dependency-cruiser 的 Vue 与 TypeScript 说明](https://github.com/sverweij/dependency-cruiser/blob/main/doc/faq.md)

## 前端质量门禁

CI 在 `web/` 安装冻结依赖，运行依赖边界、类型检查、Lint 和 Vitest 后再按应用构建。构建矩阵从 Git 跟踪的应用清单生成，遵循 `pnpm-workspace.yaml` 对独立 Web IM 的排除规则。空应用目录会跳过前端工作区与构建矩阵作业，根工作区的契约类型检查和 Console SDK 测试继续运行。

开发者、租户和运营分别运行同一套回归测试，每次加载该应用的实际路由、组合函数与 store。覆盖率计入未执行的 `src/store`、`src/hooks` 与 `src/composables` 文件，按应用分别约束 store 和组合函数的行覆盖率不低于 70%。官网运行静态路由测试，目前没有这三类目录。CI 保存 JSON 摘要和 LCOV 报告。本地运行 `pnpm --dir web lint` 和 `pnpm --dir web test:unit` 可复现这两项检查。 [Vitest 覆盖率配置](https://vitest.dev/config/coverage)

## 三端菜单清单

三个控制台各自维护 `menu-keys.json`。每条记录包含生成路由的 key、完整路径、父级 key、i18n key、图标、顺序、页面角色、常量和隐藏标记。具有业务页面的父路径使用 `overview.vue` 保留默认视图，详情和创建入口使用子路径并隐藏于侧栏。`versions`、`access`、`oauth` 是目录路由，其中 `versions` 的子入口都需要参数，所以目录路径返回首页。开发者文档入口 `/docs` 复用受配置域名约束的 iframe 视图，`/iframe-page/:url` 保留原有地址规则。菜单图标从锁定版本的本地 MDI 图标集按清单提取并随应用构建。

清单里的 `roles` 记录前端页面访问条件。后端菜单种子仍须以 catalog 方法 ID 和 Casbin 校验为准。例如运营的租户列表设计允许四种页面角色，而当前 `admin.tenants.list` 只授予 `PlatformAdmin`，因此不能用页面角色自动生成方法授权。此次增加路由和页面骨架，业务内容及登录子模块由对应后续任务接入。 [控制台路由与菜单设计](consoles.md#6-路由树)
