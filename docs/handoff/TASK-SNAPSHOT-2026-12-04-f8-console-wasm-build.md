# F8 10.1 控制台 WASM 发布构建

## 交付

`pnpm -F @mp/console-sdk build:wasm` 分别编译开发者、租户、运营管理面，将 WASM、ESM 和 TypeScript 声明输出到 `sdk/console-sdk/wasm/`。脚本先核对 wasm-bindgen 的锁定版本，按管理面隔离 Cargo 构建目录，完成路由扫描后再发布到目录。发布使用 `wasm-opt -Oz`。显式传入诊断目录时沿用三个子目录的结构。 [构建说明](../detailed-design/sdk/console-sdk.md#9-构建矩阵)

## 验收

- Cargo 依赖图分别只启用 `management-dev`、`management-tenant`、`management-ops`，三面均无 IM 依赖。
- 压缩体积分别为开发者 356,142 字节、租户 320,624 字节、运营 318,074 字节。三面均符合各自的设计预算。 [缺陷记录](../bugfix/BugFix-20261204-console-wasm-release-size.md)
- 本地 Chromium 通过标准目录和显式诊断目录共六项合同，验证生成方法、会话凭据隔离、公开接口匿名访问和运营租户头。打包清单含全部 12 个 WASM 相关文件。Console SDK 208 项单测和生成器一致性检查通过。 [浏览器合同](../../sdk/platforms/web/browser/console-contract.mjs)

下一阶段 F8 10.2 接入 TypeScript 加载器，验证推迟加载和失败回退。
