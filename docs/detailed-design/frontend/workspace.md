# 控制台工作区

`web/` 使用 pnpm 12.10.1 和 Node 20.19 或以上版本，管理开发者、租户、运营控制台与官网。仓库根目录继续以自己的锁文件管理 SDK、契约生成器和独立 Web IM。控制台工作区通过 `link:` 接入 `sdk/console-sdk`，两边分别安装依赖。

七个 `@sa/*` 包来自 Soybean Admin v2.3.0 提交 `d2dfefd757e37d8d6077ea1cea6181fb628d6097` 的同名 `packages/` 目录。Vue 和 UnoCSS 的包依赖在各自的清单中声明。包使用 `web/tsconfig.json` 的 TypeScript 基线，应用可以在自己的配置中扩展。Soybean 的 MIT 授权文本随源码保留。 [Soybean 授权](../../../web/LICENSE.soybean-admin)

在 `web/` 运行 `pnpm install --frozen-lockfile` 和 `pnpm -r typecheck`。仓库根目录的 SDK 和契约检查继续从根锁文件安装。各应用的构建、启动和路由清单由后续任务分别验收。 [控制台设计](consoles.md)
