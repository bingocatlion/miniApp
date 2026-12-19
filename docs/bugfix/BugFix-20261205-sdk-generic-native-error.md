# 通用 UniFFI 错误丢失平台请求记录

平台设备登记返回 1206 时，通用 Swift 和 Kotlin 接口只能读到 API 错误分类。Rust SDK 已解析服务端错误记录，旧 UniFFI 的扁平枚举只输出分类与字符串。实际编码回归在修复前触发 `generic UniFFI error omitted the platform request ID`。

将通用 UDL 错误迁为带字段的接口，复用 `PlatformRequestFailure`。各分类沿用现有序号并编码同一份记录。SDK 本地错误从共享目录生成文案。原生宿主、IM 和其他兼容入口选择原有分类后保留源记录。

回环 HTTP 返回 1206。Swift 和 Kotlin 进程均通过实际原生库调用 `prepareLaunch`，读取代码、错误键、展示文案、请求 ID、重试标志、详情和恢复类别。Kotlin 也验证了结构化记录读写及序号 17 的 501 分类。生成代码和原生库使用同批构建产物。 [绑定接入说明](../detailed-design/sdk/bindings.md)
