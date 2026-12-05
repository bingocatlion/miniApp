# Android 发布检查覆盖 Kotlin 挂起接口

发布门禁原先核对 AAR 内的 Kotlin 类、ELF 架构及 JNI 导出。把生成接口中的 `MpSdk.bindApp` 改成普通函数后，门禁仍进入 AAR 检查。JNI 符号名可以相同，无法单独证明 Kotlin 调用会挂起。

`verify_android_aar.py` 在处理包之前，检查生成的 `MpSdkBuilderInterface.build` 和 `MpSdkInterface.bindApp` 均声明为 `suspend`。JitPack 制品组装复用同一检查。模拟同步回归在原检查进入 ZIP 读取时失败，更新后在读取之前得到明确的签名错误。旧客户端导出、错误 ELF 架构及缺少 ABI 的拒绝回归继续运行。 [发布检查](../../scripts/ci/verify_android_aar.py) [回归用例](../../scripts/ci/test_verify_android_aar.py)
