# Android Dimina 订阅回调缺失

实际 worker 可以用有效票据调用一次性 `watch`，随后经 `wx.extOnBridge` 等待首帧时无法得到事件。Android 适配只登记了一次性标准 API。Dimina 的全局扩展回调缺少实际 Activity 和 appId，无法定位所属容器。

为已编译的事件目录登记 `<Module>_onEvent` 标准 API，按 Dimina 提供的真实 Activity 和 appId 查找宿主准入票据，再由 Rust 绑定事件流。SDK 回调返回原工作线程后，将事件转交主 Looper。替换或销毁 Activity 时释放旧回调并阻止已排队的旧事件提交给页面。

旧 AAR 在 `MP_BR03_READY` 断言失败。同一套原生 SDK 更换适配 AAR 后，通过两条订阅首帧、重复取消、Activity 替换和票据终止的回归。 [设备验收](../handoff/TASK-SNAPSHOT-2026-12-03-f7-android-bridge-subscriptions.md)
