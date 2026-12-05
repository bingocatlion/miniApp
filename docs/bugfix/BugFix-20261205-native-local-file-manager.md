# 原生媒体缓存与旧 HTTP 认证分离

本地媒体处理以前需要先创建旧认证管理器和文件客户端。宿主示例为本地媒体构造了无实际用途的网络地址，标准 UDL 因此携带旧认证类。新增导出合同在基准代码复现 `platform UDL exposes interface AuthManager`。

`FileManager.openLocal` 使用宿主提供的绝对目录打开媒体缓存，SDK 只初始化缓存状态。旧文件客户端的端点和认证信息作为同一个可选传输配置保存。缺少传输授权时，兼容远程操作返回 9012。应用文件的授权上传、查询、下载和队列由 `AppSession` 提供。

标准生成排除 `AuthManager`、`AuthEventListener` 和旧 `FileClient`。旧构造器及回调可以通过 `legacy-client` 生成。Android 发布门禁同时核对标准本地工厂、JAR 类和底层 ABI 符号。 [绑定调用示例](../detailed-design/sdk/bindings.md#原生本地媒体缓存)
