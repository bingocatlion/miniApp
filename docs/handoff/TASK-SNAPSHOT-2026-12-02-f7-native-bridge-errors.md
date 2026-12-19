# F7 原生桥错误回执

原生新增保留错误详情的调用与订阅入口，旧入口保持兼容。Android 适配层接入新入口。生成的 Kotlin 绑定在既有内容上增加两个方法和错误类型。

Rust 的 Host 与 Host IM 配置各通过 3 项合同。生成的 Swift 绑定使用真实静态库复验共享 1302 样本。Android Debug 和 Release 各 9 项测试全绿。 [验收回执](../gates/evidence/f7-local-native-bridge-errors-396382fa/receipt.json)

F7 仍为 34/67。真实 Android Dimina 容器的 BD-03、跨平台流式回调和性能采样继续跟踪。
