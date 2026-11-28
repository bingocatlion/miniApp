# BF-20261128-46 wx 兼容构建重复生成错误类型

Vitest 使用源码时，兼容接口能正确识别 `MpError`。在 QuickJS 加载构建产物后，兼容入口内联了自己的 `MpError`，导致回调中的错误类型和主 SDK 不一致，部分平台字段也会在再次归一化时丢失。

ESM 和 CJS 的兼容入口都从同格式的主入口加载 SDK 与 `MpError`。CJS 最初把默认导入包装成了模块对象，改用同一个 SDK 的命名导出。QuickJS 和 Node CJS 都验证两入口只握手一次，QuickJS 的回调保留请求 ID 和错误键。真实 Chrome worker 同时验证错误类型和宿主返回的 `details.reason`。
