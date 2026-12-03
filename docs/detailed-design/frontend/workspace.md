# 控制台工作区

`web/` 使用 pnpm 12.10.1，管理开发者、租户、运营控制台与官网。仓库根目录继续以自己的锁文件管理 SDK、契约生成器和独立 Web IM。控制台工作区通过 `link:` 接入 `sdk/console-sdk`，两边分别安装依赖。

七个 `@sa/*` 包来自 Soybean Admin v2.3.0 提交 `d2dfefd757e37d8d6077ea1cea6181fb628d6097` 的同名 `packages/` 目录。Vue 和 UnoCSS 的包依赖在各自的清单中声明。包使用 `web/tsconfig.json` 的 TypeScript 基线，应用可以在自己的配置中扩展。Soybean 的 MIT 授权文本随源码保留。 [Soybean 授权](../../../web/LICENSE.soybean-admin)

在 `web/` 运行 `pnpm install --frozen-lockfile` 和 `pnpm -r typecheck`。仓库根目录的 SDK 和契约检查继续从根锁文件安装。各应用的构建、启动和路由清单由后续任务分别验收。 [控制台设计](consoles.md)

## 开发者控制台骨架

`web/apps/developer` 移植同一提交的 Vue 入口、布局、路由生成器和构建插件。开发模式仅监听回环地址，请求代理指向本地开发者 API。生产模式地址和界面层开关由应用的 Vite 环境变量声明。Vite Plus 1.1.0 的 Node 运行版本由应用清单固定为 `^22.18.0 || ^24.11.0 || >=26.0.0`。

登录页、错误页与 iframe 常量路由由本地生成的路由表注册。匿名打开登录页或错误页时无需访问 API。工作台保留空壳供后续任务接入，登录传输、MFA 和动态授权菜单按 F8 的适配层与认证任务接通。 [登录和路由设计](consoles.md#5-路由elegant-router--动态菜单)
