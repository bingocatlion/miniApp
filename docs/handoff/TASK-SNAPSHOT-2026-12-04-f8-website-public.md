# F8 9.4 官网公开目录与文档站

## 交付

官网通过 `@sa/axios` 调用同源公开接口。语言选项来自平台配置，读取失败时保留内置语言。公告按页显示，标题和正文按当前语言及默认语言回退。正文使用文本渲染。服务端通过受限数据库函数读取两个公开设置，保留未过期的已发布公告，Redis 缓存源数据 60 秒。

官网生产构建输出到 `web/apps/website/dist/`，VitePress 文档构建输出到 `dist/docs/`。首页提供文档入口。VitePress 使用独立解析的兼容 Vite。 [官网构建说明](../detailed-design/frontend/consoles.md#131-构建) · [文档构建缺陷记录](../bugfix/BugFix-20261204-vitepress-docs-bundler.md)

## 验收

- 本机 Chromium 从生产预览打开首页、切换语言、展开公告、翻页并打开文档站。公开接口失败时页面仍可导航。官网流量和产物中均未发现 WASM。 [浏览器用例](../../web/e2e/website-public.mjs)
- 隔离 PostgreSQL、Redis 和正式 API 二进制联调通过。生产浏览器从真实接口获取两种语言，只显示已发布且有效的公告；Redis 首次读回 TTL 为 59 秒。
- 冻结依赖安装、官网和文档生产构建、前端 166 项单测、服务端真实运行时 11 项合同、迁移锁 3 项测试、接口生成物一致性检查均通过。

本地复测先构建官网，再执行 `node web/e2e/website-public.mjs`。浏览器用例需要预先安装根与 Web 工作区依赖和本机 Chrome。

下一阶段为 F8 10.1 三个控制台 WASM 构建。
