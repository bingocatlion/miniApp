# BF-20261203-F6-AUTH-07 Harmony 原生账号缺少宿主入口

Harmony 的真实 SDK 已支持映射账号绑定和 Wire2，但宿主接口缺少平台原生账号的发码、注册、登录与授权。实库测试在确认 Harmony 本机 N-API 签名可用后，因 `requestNativeOtp` 未导出而失败。

新增共享 C ABI 的原生账号操作，由 N-API 在异步请求中分发。签发方的授权显示数据通过现有宿主 Port 交给受信 UI。原生账号继续使用现有设备挑战和应用票据，IM 复用 Android、iOS 同款交互式授权逻辑。

Node 驱动的本机验收应在 SDK 关闭回执返回后再发出成功标记。测试进程收到标记后会关闭控制管道。 [实库合同与复验](../handoff/TASK-SNAPSHOT-2026-12-03-f6-harmony-native-wire2.md)
