# BF-20261219-WEB-277 Vite SDK WASM 文件系统白名单

## 现象

`browser-sdk.test.mjs` 的三个真实浏览器用例无法加载冻结 SDK 的 WASM。Vite 返回 403，浏览器报错为 `failed to fetch Wasm`。

## 根因

`web/apps/im/vite.config.ts` 的开发服务器没有声明 `sdk/bindings-wasm/pkg-web`。SDK JavaScript 通过 Vite `/@fs` 请求预编译 WASM，路径落在默认 web 工作区之外。

## 修复

为 Vite 增加精确文件系统白名单。白名单包含 web 工作区和 `sdk/bindings-wasm/pkg-web`，没有放宽到仓库根目录或任意文件路径。修复只影响开发服务器读取现有预编译 SDK，不触发 WASM 构建。

## 验证

- 修复前 Chromium 和 WebKit 各为 134/137，三个 SDK 初始化用例因 403 失败。
- `node --test scripts/browser-sdk.test.mjs` 通过 5/5。
- Chromium 完整兼容套件通过 137/137。
- Playwright WebKit 完整兼容套件通过 137/137。
- TypeScript 检查和 `git diff --check` 通过。

## 证据

- 修复前 Chromium 日志 `/private/tmp/standalone-web-im-main-browser-compat-chromium-20261219.log`
- 修复前 WebKit 日志 `/private/tmp/standalone-web-im-main-browser-compat-webkit-20261219.log`
- 修复后 Chromium 日志 `/private/tmp/standalone-web-im-main-browser-compat-chromium-20261219-fixed.log`
- 修复后 WebKit 日志 `/private/tmp/standalone-web-im-main-browser-compat-webkit-20261219-fixed.log`
