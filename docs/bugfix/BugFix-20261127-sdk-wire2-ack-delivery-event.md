# BF-20261127-25 · Wire2 确认范围错误事件

真实 Noise RED 中，网关返回 `QTS_ACK_BEYOND_DELIVERED`，SDK 完成重取和确认。应用监听器读取错误时得到 `Empty`。

SDK 在当前链路首次命中守卫后、发起修复取件前发布 `SyncError`，原生原因是 `AckBeyondDelivered`。Web 回调和 FFI 使用同一 JSON 字段和值。第二次被拒时终止该链路的确认尝试，仍可继续账号差量。

Noise 覆盖修复成功与重试仍被拒绝两种结果，分别验证应用位置、已确认位置和每条链路一次事件。
