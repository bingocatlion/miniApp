# iOS 宿主演示缺少共享平台实现

在本机构建 iOS IM 网络界面测试时，旧的 Xcode 工程仍记录已删除的 `KeychainSecureCredentialStore.swift`。用现行共享桥接源码重建后，`MpPlatform` 进一步报出缺少 `MpIOSPlatformMediaProcessor` 和 `MpIOSPlatformMediaCompositionProcessor`。原演示包只编译生成绑定，当前宿主还需要同一模块内的 Keychain、文件封装和原生媒体实现。 [原生宿主入口](../../sdk/platforms/ios/Sources/MpSdkDimina/MpPlatform.swift)

资源准备步骤现在从平台 SDK 源码装配共享实现。演示包按平台 SDK 的版本约束使用 Lottie 4.3.4。用 XcodeGen 重新生成工程更新源文件清单。 [演示准备脚本](../../examples/host-demo/ios/prepare_local_launch.py) [SwiftPM 清单](../../examples/host-demo/ios/Package.swift)

用已核验的 DiminaKit 1.8.0 源码和本机 Lottie 产物重建，iOS 网络界面测试通过。Android 和 iOS 演示同时连接真实本机 Auth 与 Wire2。持久日志与设备收到的七条消息位置一致。 [本机回执](../gates/evidence/f7-local-android-ios-im/receipt.json)
