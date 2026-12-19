# Android SDK 发布门禁覆盖安装 APK

SDK 的 Android 作业此前只验收发布 AAR。Gradle 生成的安装 APK 还包含 DEX、依赖和资源，因此 AAR 通过无法证明 APK 的三个管理面路径均为零。工作流回归先捕获缺少 `assembleDebugAndroidTest` 的问题。

Android 作业现构建三 ABI instrumentation APK，并在 JitPack staging 前扫描 APK 和 AAR 的解压成员。两份包中 `arm64-v8a`、`armeabi-v7a`、`x86_64` 的 SDK 库逐字节比较。门禁拒绝含管理面路径、缺少 ABI 或包含不同 SDK 库的 APK，失败时 staged checkout 不会生成。通过后登记 APK 的 SHA-256。 [本地复验命令](../../sdk/platforms/android/README.md#verify-the-android-release)

JitPack 的模拟 Kotlin 文件也已补齐 suspend 方法声明。此前夹具只模拟了 FFI 导出名，现有发布校验已同时要求 `RequestClient`、`TrackClient`、`AppSession` 等宿主接口的协程签名。发布签名校验沿用现有规则。 [回归用例](../../scripts/ci/test_stage_android_jitpack_release.py)

```sh
node --test scripts/ci/source-workflows.test.mjs
python3 -m unittest discover -s scripts/ci -p test_stage_android_jitpack_release.py
python3 -m unittest discover -s scripts/ci -p test_verify_native_sdk_surface.py
```
