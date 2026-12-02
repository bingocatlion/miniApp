# Android Dimina 宿主演示

宿主通过 Dimina v1.8.0 的公开启动入口打开安装包内的 WeUI 示例。Gradle 从本机 Dimina 示例目录复制 `config.json` 和 ZIP 到 APK 的 `assets/jsapp`。Gradle 依赖使用已发布的 JitPack AAR。

## 本机启动

准备 JDK 17、Android SDK 36、支持 ARM64 的 Android API 26+ 设备，以及 Dimina 的 `shared/jsapp/wx92269e3b2f304afc` 目录。若 Dimina 参考检出位于仓库的 `dimina/`，可以省略 `-Pmp.demo.sampleDir`。

```sh
./gradlew -Pmp.demo.sampleDir="$DIMINA_SAMPLE_DIR" :app:installDebug
```

在设备上打开“小程序 Android 宿主”，点击“启动示例小程序”。首页应显示以“WeUI 是一套”开头的正文。安装完成后，内置包可以离线启动。

## 仪器测试

选定本机 Android 设备，将其序列号设为 `ANDROID_SERIAL`。

```sh
./gradlew -Pmp.demo.sampleDir="$DIMINA_SAMPLE_DIR" :app:connectedCheck
```

也可直接安装同一套 APK 并通过 ADB 运行测试。

```sh
./gradlew -Pmp.demo.sampleDir="$DIMINA_SAMPLE_DIR" :app:assembleDebug :app:assembleDebugAndroidTest
adb -s "$ANDROID_SERIAL" install -r app/build/outputs/apk/debug/app-debug.apk
adb -s "$ANDROID_SERIAL" install -r app/build/outputs/apk/androidTest/debug/app-debug-androidTest.apk
adb -s "$ANDROID_SERIAL" shell am instrument -w \
  -e class co.mp.demo.android.SampleLaunchTest \
  co.mp.demo.android.test/androidx.test.runner.AndroidJUnitRunner
```

2026-12-02，在 API 34 ARM64 模拟器上通过 ADB 运行，上述用例确认实际显示 WeUI 正文。Gradle `connectedCheck` 离线缺少测试平台依赖，联网补齐依赖后执行期间模拟器因本机磁盘空间不足停机，该次 Gradle 执行未产生有效设备回执。
