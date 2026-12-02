# Harmony 扩展派发的容器身份

扩展由 `DMPApp` 按实例注册。Dimina 1.8.0 允许宿主替换 `appConfig`。原处理器在注册时只捕获 App ID 字符串，配置变更后仍将旧 ID 交给 Rust。基线联测中，修改配置后用旧授权请求调用 `MPAuth.__hello` 走了成功回调。

处理器在派发时从所属 `DMPApp` 读取当前 App ID，原样传给 Rust 做票据校验。事件监听也通过该 App ID 查询票据。复验中，原请求返回 1302，拒绝保留请求号和 `ticket_mismatch`。两份独立 App 配置重复使用同一请求，只有授权的配置成功。

本机实际执行 Dimina 1.8.0 的 `DMPMap`、应用模块生命周期、扩展派发及真实 NAPI/Rust，系统界面和 `DMPApp` 构造由宿主测试替身提供。四项联测包含嵌套值往返、作用域校验及订阅取消。Harmony HAR、ArkTS 构建与设备 BD-03 待验收。 [本机回执](../gates/evidence/f7-local-harmony-ext-registration-a5883176/receipt.json)
