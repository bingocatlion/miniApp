# iOS 宿主桥全量目录与账号接入

iOS 启动会话保管由平台签发的票据。此前组合宿主的公开入口无法用该票据建立应用账号会话，组合初始化也没有承接开发者授权的受信回调。全量桥验收依赖账号绑定后的能力和授权入口。

`MpMiniProgramLaunch.bindApp(hostUserToken:)` 在宿主内用本次启动票据和规范 appId 完成绑定。`MpPlatform.initialize(config:signer:consent:)` 把原生授权选择交给现有的 `PlatformConsentUi`。XCTest 使用真实发布包的 Dimina 逻辑线程，在本机签名夹具验证受信提示和 `9003` 取消回执，并在同一会话验证其他共享样本。 [验收回执](../gates/evidence/f7-local-ios-bridge-catalog/receipt.json)
