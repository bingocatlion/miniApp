# 开发者邮箱验证页的过渡根节点

本地 Chrome 在完成邮箱验证后显示 `Vue Transition Multiple Root Nodes Error`。登录模块的过渡组件需要单一根节点，验证提示和返回登录链接当时各占一个根。开发版错误浮层拦住了点击。

验证页将状态提示和登录链接放进同一容器，沿用登录页过渡。Chrome 复验覆盖旧邮件链接、验证成功后移除 URL 令牌、点击返回登录以及进入首页。 [验证组件](../../web/apps/developer/src/views/_builtin/login/modules/verify-email.vue) · [浏览器用例](../../web/e2e/mock-server/developer-registration.mjs)
