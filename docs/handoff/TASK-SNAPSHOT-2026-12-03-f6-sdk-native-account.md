# F6 Rust 原生账号交互

`MpSdk::native_account()` 提供受信宿主使用的发码、注册、口令登录和验证码登录。账号请求使用已经登记的匿名设备会话发送到配置的 Auth issuer。成功后 SDK 验证签发的设备凭据、平台用户引用与有效期，新会话可直接供后续 `bind_app` 使用。旧设备绑定消失时，已有应用会话、应用 OAuth 凭据与启动票据一并撤销。 [使用方法](../detailed-design/sdk/mp-sdk-core.md)

回环 HTTP 合同分别在发码桩、登录桩、旧应用句柄仍可读取用户以及重复使用已撤销设备凭据时触发预期失败。用例覆盖 Ed25519 设备证明、注册后复用新会话、1104 后继续使用同一匿名凭据、验证码的前导零、已绑定设备不能再发码、3414 后显式重试先签发新设备会话，以及匿名续期后撤销旧账号权限。 [设备合同](../../sdk/core/tests/platform_device_session.rs)

启用 `updates,request,rustls-tls` 后，串行设备会话 30 项和桥接 14 项通过。一次桥接并行运行的脱敏日志条数断言波动，使用同一制品重跑并行用例 14 项通过。设备会话合同包含 SC-03 的十路令牌刷新共享验证。桥接合同包含受信请求、开发者授权与启动令牌隔离。

内核以 `updates,request` 编译至 `wasm32-unknown-unknown` 通过。当前宿主绑定尚未导出这些账号操作。

F6 4.7 仍跟踪原生登录界面、各语言宿主导出与真实本地 Auth 的 SDK 联调。实际邮件与短信供应商接收验证由通知投递阶段继续跟踪。 [OpenSpec 任务](../../openspec/changes/f6-sdk-core-and-bindings/tasks.md)
