# 原生独立 IM 构造与 Wire2 授权

原生诊断持有 Wire2 授权，却需要先构造一个空的旧 HTTP `AuthManager` 才能取得 SDK 实例执行器。新增 UDL 合同在标准配置中实际检测到 `AuthManager auth_manager`，断言失败。

`MessagingClient.forWire2` 直接创建独立执行器和更新存储，宿主可先挂监听器，再导入协议授权。首次导入前拒绝发送。导入成功后，本地读回执和回复定位使用当前 Wire2 用户。旧构造器沿用传入的执行器和 HTTP 登录，在 `legacy-client` 中生成。Swift 和 Kotlin 现有的恢复、授权 TTL 及频道诊断仍调用原接口，初始化改走独立工厂。

Android AAR 校验要求 `forWire2` 的原生符号，并拒绝两种旧构造符号。UDL 合同保留群聊和频道操作及 `AppSession.im()`。 [绑定入口](../detailed-design/sdk/bindings.md#21-新增-udl节选)
