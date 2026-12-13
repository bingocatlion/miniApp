# BF-20261202-24: WASM 浏览器平台 IM 类型声明缺失且主声明重复导出

## 现象

Rust/WASM 的 `MessagingClient` 已导出 `configureProtocolRuntimeFromPlatform`，浏览器合同测试也调用该入口，但 `types/index.d.ts` 和 `typescript/index.d.ts` 缺少该方法及 `ImEncryption`。应用无法对平台设备会话入口做 TypeScript 类型检查。直接编译主声明文件时，重复的类声明与末尾 `export { ... }` 列表又触发 TS2323/TS2484。

## 根因

手工维护的 WASM 声明没有同步新的 wasm-bindgen 方法；主类型文件将类声明写成 `export declare class` 后，又保留 wasm-bindgen 风格的重复 export block。应用包构建未直接编译 SDK 类型，因此之前未暴露此问题。

## 修复

- 在两份公开声明中增加 `ImEncryption`、平台设备会话入口和加密配置入口的准确参数/返回类型。
- 删除主声明文件中对已导出类的重复 export block。
- 增加声明编译样例和 SDK README 调用示例。

## 回归

```sh
web/apps/im/node_modules/.bin/tsc --noEmit --strict --target ES2022 \
  --moduleResolution bundler --module esnext --lib ES2022,DOM \
  sdk/bindings-wasm/tests/types/im-platform-runtime-types.ts
```

类型合同编译通过。该检查不替代 wasm-pack 生成、浏览器 Auth 服务或 Wire2 真实连接验收。
