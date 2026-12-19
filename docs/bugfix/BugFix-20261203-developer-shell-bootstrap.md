# BF-20261203-F8-01 开发者控制台匿名启动

在动态路由模式下打开 `/login`，浏览器报告 `anonymous /login must use local constant routes`。Soybean 模板先请求 `/proxy-default/route/getConstantRoutes`，随后主题和语言组件访问 Iconify 的公共图标服务。

常量路由现由本地生成的路由表注册，主题和语言组件在构建时解析图标。登录表单去掉样例账号，空表单只显示字段校验。开发服务器默认仅监听回环，移植时删除了模板中的演示请求头。

本地 Chrome 验证桌面登录页、移动端从首页跳转登录、直接打开 404。开发版与生产预览的场景均未发起 API 或外部资源请求，浏览器无运行错误。生产预览还用本地拦截检查了文档 iframe 的允许来源、沙箱属性与其他来源拒绝。 [工作区设计](../detailed-design/frontend/workspace.md)
