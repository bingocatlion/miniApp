# 控制台 SDK 的 ESM 子路径与类型声明

已编译 SDK 的 `./tenant` 导入首先返回 `ERR_PACKAGE_PATH_NOT_EXPORTED`。补齐导出后，独立 NodeNext 类型检查报告 `TS2835`。三个生成命名空间的声明引用了省略扩展名的 `./types`，bundler 模式接受该写法，NodeNext 要求明确的 ESM 路径。

从生成器统一写入相对 `.js` 路径。声明跟随发布包导出，保留租户 `reviews.decide` 的参数和类型检查。回退管线读取生成的响应信封字段，并继续验证原始 HTTP 载荷。 [生成器](../../scripts/contract/gen-ts.mjs) · [NodeNext 验收](../../sdk/console-sdk/tests/verify-exports.mts)
