# VitePress 文档构建使用兼容的 Vite

官网工作区的 Vite 覆盖规则会把 VitePress 1.6.4 的构建依赖解析到 Vite+。该版本 VitePress 的生成插件依赖 Rollup 的 bundle 写入行为，Vite+ 的 Rolldown 构建发出忽略写入的诊断。

只将 VitePress 1.6.4 的直接 Vite 依赖固定到其兼容范围内的 Vite 5.4.21。官网应用继续通过 Vite+ 构建。重新安装冻结锁文件后，生产构建正常完成，浏览器在 `/docs/` 加载文档及其 JavaScript 资源。 [VitePress 配置参考](https://vuejs.github.io/vitepress/v1/reference/site-config)
