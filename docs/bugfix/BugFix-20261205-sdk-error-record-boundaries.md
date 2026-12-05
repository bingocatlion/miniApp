# C ABI 与 WASM 宿主丢失服务端错误记录

旧的 C ABI 和 WASM 宿主分别重建错误响应。C ABI 审批拒绝用例收到正确的 `3902`，但错误键被转换为 `error.general`。旧 WASM `Error` 包装器收到等价的拒绝后，错误键、请求 ID 和详情为空。

`SdkErrorRecord` 是公共响应数据的 Rust 类型。平台 HTTP 解码、原生 C ABI 和 WASM Host 围绕这一记录工作。本地错误应用同一个错误码目录，服务端记录由原响应提供各字段。桥接事件优先用调用关联的请求 ID，诊断使用安全短语。

回归检查包含 C ABI 审批拒绝、浏览器签名设备登记收到 `1206`、以及旧 WASM `Error` 对象上的详情与请求 ID。 [SDK 错误映射](../detailed-design/sdk/mp-sdk-core.md#9-错误类型与-error-codesmd-映射)
