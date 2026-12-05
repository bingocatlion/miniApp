# SDK 将标准 OAuth 拒绝误判为网络故障

宿主请求、应用令牌和 IM 凭据交换分别解析 HTTP 错误，并要求响应中有数字 `code`。合法的 `{"error":"invalid_grant"}` 无法通过旧解码器。回归用例的断言在修改前得到 `1000`，预期为 `3411`。

三条路径现在共享平台错误解码。响应提供数字码时直接使用该码。OAuth 4xx 或 5xx 错误省略数字码时，按词典反查标准错误名。结构化记录保留服务端文案、请求 ID 和详情，`Display` 与 `Debug` 只输出安全摘要。重试类别由词典决定，现有调用方继续按各自的请求条件决定是否重试。 [SDK 错误映射设计](../detailed-design/sdk/mp-sdk-core.md#9-错误类型与-error-codesmd-映射)

回归覆盖所有服务端错误码和校验码区间、六个 OAuth 标准错误名、数字码优先级、无效码和响应边界。IM 凭据测试使用回环 HTTP 服务发出 `slow_down`，核对 `1005`、R2 和请求 ID 均经过原生 SDK 错误转换。 [IM 回环用例](../../sdk/core/tests/im_credential_exchange.rs)
