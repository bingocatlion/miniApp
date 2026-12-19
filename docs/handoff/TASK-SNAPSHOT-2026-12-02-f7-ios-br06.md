# F7 13.2 iOS BR-06 桥耗时

Release XCTest 使用 iOS 27.2 iPhone 17e 模拟器、真实原生 Swift SDK、DiminaKit v1.8.0 和回环分发夹具。小程序完成 32 次预热和 1,000 次采样，逐次验证握手回调。

已注册的同步处理器在 Dimina JavaScriptCore 服务线程运行，p99 为 0.015792 ms。每次成功回调都在 iOS 主线程执行，p99 为 0.023958 ms。验收分别计量两个窗口。缺少计时探针的对照版在成功回调后因找不到原生数据而失败，启用探针后测试通过。

本机静态扫描通过。iOS 物理设备和原生全量桥 fixture 继续跟踪，F7 8.3 和 13.2 保持开放。 [基线](../../perf/baseline/sdk-bridge-br06.md#ios-simulator) [复验命令](../../examples/host-demo/ios/README.md#ios-桥耗时-br-06)
