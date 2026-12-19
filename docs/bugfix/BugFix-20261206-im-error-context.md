# IM 错误调试原因

统一 Rust SDK 错误结构后，`Debug` 只显示公共错误码，六项原有回归无法读到临时口令周期、E2EE 参数长度和用户 ID、撤回窗口、助理应答解析的原因。公共错误码和旧版 IM 数字错误码沿用原分类。

Rust 错误可在指定调用点附带固定的诊断文本。群和频道共用撤回时限的诊断，宿主错误转换保留诊断文本。助理应答解析输出固定描述，避免解码器错误格式化原始回复值。Swift、Kotlin、WASM 和 C ABI 的公共错误记录使用原有字段。 [错误设计](../detailed-design/sdk/mp-sdk-core.md#9-错误类型与-error-codesmd-映射)

六项原有断言继续检查具体原因。新增回归核对 `Debug`、`Display` 和公共 JSON 的脱敏效果，同时验证宿主错误转换及数字错误码。 [回归代码](../../sdk/core/src/im/group/peer_ops.rs)
