# 原生 IM 凭据错误丢失平台记录

Auth 返回的 OAuth 拒绝到达 Rust SDK 后已有平台记录。原生入口在交出结果前把这份记录转成通用 `ApiError`。本机回环接口返回 `slow_down` 时，旧路径可以识别 `1005`，Swift 和 Kotlin 最终只能收到通用错误。

`AppSession.imWithDetails()` 与带加密模式的独立 IM 构造入口在凭据错误路径返回 `PlatformRejected`。记录携带错误码、词典键、文案、请求 ID、可重试标志、JSON 详情和恢复类别。现有 `SdkError` 的外部 ABI 仍用于只返回分类的接口。启动和原生账号的分类转换识别新结构化错误中的数字码。 [绑定接入说明](../detailed-design/sdk/bindings.md#swift-私聊实库合同)

回归测试通过真实回环 HTTP 发出 `429 slow_down`。修复前在 UniFFI 读回时只得到 `OpenFailed`，修复后可逐字段核对 `1005`、`R2` 和请求回执。启动验收用分发设备登记拒绝验证原生调用仍可拿到 `1206`。 [原生 IM 测试](../../sdk/bindings-ffi/src/im_client.rs) [宿主测试](../../sdk/bindings-ffi/tests/host_foundation_test.rs)
