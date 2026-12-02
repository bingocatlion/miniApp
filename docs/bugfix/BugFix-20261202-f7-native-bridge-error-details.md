# BF-20261202-F7-03 · 原生桥拒绝保留错误详情

原生宿主调用桥方法时，Rust 已生成规范失败 JSON。旧 UniFFI 平面错误在跨语言时只携带通用错误文本，Android 适配层因此给出 1000，丢失桥返回的 1302、请求 ID 和拒绝原因。

新增带详情的调用与订阅入口，共用原路由和回调生命周期。桥拒绝以独立的 `BridgeCallError.Rejected` 携带原始协议 JSON，执行器失败仍是宿主错误。旧方法和出错类型保持兼容。Android 适配器读取生成异常的结构化字段并转交失败回调。

Rust 契约分别比较调用和订阅拒绝与共享样本。实际 Swift 程序经生成绑定和静态库复验两条拒绝，也检查旧方法仍返回 `SdkError.ApiError`。Android Debug 和 Release 的测试验证错误码、请求 ID 和拒绝原因实际进入失败回调。 [验收回执](../gates/evidence/f7-local-native-bridge-errors-396382fa/receipt.json)
