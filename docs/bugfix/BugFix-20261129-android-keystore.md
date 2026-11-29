# BF-20261129-96 · Android Keystore 存储与测试 APK

关闭 P2P 的默认测试 APK 编译时在 `P2pMailboxSyncSummary` 报未解析引用。消息恢复断言继续在默认套件运行。原 P2P 邮箱断言保留在 `-Pmp.p2p=true` 选择的源集。Gradle 源集报告已核对两种配置。

模拟器上的安全存储合同先以 `NotImplementedError` 失败。Android 实现用 AndroidKeyStore 的 AES-GCM 密钥加密凭据。在 `noBackupFilesDir` 中，同一条记录经过同步写入和原子替换。文件锁保护多实例和多进程写入。命名空间与键绑定到密文认证数据。

API 34 ARM64 模拟器的默认 SDK 套件通过 15 项，演示视频夹具缺失跳过 1 项。四项新测试验证存储实例重开、命名空间隔离、密钥不可导出、跨位置复制密文失败、读取中断写入前的值，以及从 Keystore 加载 Wire2 密钥后启动和关闭原生 SDK。Debug 和 Release 单测各通过 53 项，各跳过同一视频夹具用例。ARM64 发布 AAR 含新存储类。

从 `sdk/platforms/android` 构建测试 APK，并用已启动的测试设备直接运行默认 SDK 套件。

```sh
./gradlew -Pmp.android.abis=arm64-v8a assembleDebugAndroidTest
adb -s "$MP_TEST_ANDROID_SERIAL" install -r \
  build/outputs/apk/androidTest/debug/mp-sdk-android-debug-androidTest.apk
adb -s "$MP_TEST_ANDROID_SERIAL" shell am instrument -w \
  -e class co.mp.sdk.MpSdkInstrumentationTestSuite \
  co.mp.sdk.test/androidx.test.runner.AndroidJUnitRunner
```

发布流水线中的其他 ABI 与移动宿主实库联调继续按 F6 任务清单验收。 [Android 存储调用方式](../detailed-design/sdk/bindings.md#android-keystore-凭据存储)
