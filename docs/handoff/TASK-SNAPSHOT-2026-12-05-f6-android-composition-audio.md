# F6 7.2 Android 合成音轨

Android 默认宿主支持用外部音轨替换原声，将原声与多条外部音轨混合，以及输出静音。小程序可通过 `audioMixPolicy` 和 `audioCodec` 选择模式。每条音轨按时间线指定起止时间、素材偏移、增益和淡入淡出。 [小程序用法](../detailed-design/sdk/miniapp-js-api.md#7-mpmedia) [宿主支持范围](../detailed-design/sdk/bindings.md#swift-和-kotlin-的应用视频合成)

API 34 模拟器通过 16 项设备测试。新增三个设备用例回读 AAC 波形，验证裁切、音量、淡入淡出、44.1 kHz 双声道和 48 kHz 单声道素材的重叠混音，以及超时回收。Release 单元测试通过 76 项，保留一项既有跳过。小程序 JS 通过 29 项和类型检查。 [设备测试](../../sdk/platforms/android/src/androidTest/kotlin/co/mp/sdk/MpAndroidAudioCompositionTest.kt) [问题记录](../bugfix/BugFix-20261205-android-composition-audio.md)

F6 维持 57/73。Android 指定帧率、双端图层渲染和其余宿主端口继续跟踪。 [OpenSpec 任务](../../openspec/changes/f6-sdk-core-and-bindings/tasks.md)
