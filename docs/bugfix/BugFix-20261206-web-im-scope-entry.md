# BF-20261206-WEB-253 独立静态服务的 IM Worker 入口

浏览器访问 Worker 的 `/im/` 作用域入口时，独立静态服务返回 404。Vite 预览能打开该地址，原浏览器用例未覆盖独立路由。

静态服务现在直接为 `/im/` 提供应用入口及内容安全策略。HTTP 回归核对状态码和内容，并验证未由 Worker 处理的媒体路径维持 404。Chromium 与 Playwright WebKit 打开实际构建包，核对登录页面、原地址和同源 Worker 接管。 [验收回执](../../openspec/changes/standalone-web-im/evidence/local-web-im-scope-entry.json)
