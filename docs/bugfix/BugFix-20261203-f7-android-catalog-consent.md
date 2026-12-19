# Android Dimina 宿主授权取消

Android 全量桥夹具对 `MPAuth.authorize` 的 `user_cancelled` 样本失败。组合宿主通过 `MpPlatform.init` 构建 SDK，但没有入口安装已有的 `PlatformConsentUi`。SDK 取得授权提示后无法把选择交给宿主。

`MpPlatform.init` 的新重载在构建前安装受信授权回调。原重载继续用于无需授权界面的宿主。实际 Dimina worker 向本机签名 Auth 夹具获取提示，Android 宿主返回拒绝，夹具校验该提示的拒绝回执，worker 收到精确的 `9003` 失败体。静默授权另外验证了授权码与 PKCE verifier。 [全量验收](../handoff/TASK-SNAPSHOT-2026-12-03-f7-android-bridge-catalog.md)
