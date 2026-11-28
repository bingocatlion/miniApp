# BF-20261128-45 一次桥调用被登记为常驻回调

Dimina 的 `wx.extBridge` 默认把回调登记为常驻，长期运行的小程序会保留每次普通调用的回调。`extOnBridge` 才需要常驻注册。

小程序 SDK 在普通调用的 `data` 上以不可枚举属性提供 `isSustain=false`。Dimina 在本地读取后按一次调用登记。JSON 序列化和结构化克隆省略该属性，Rust 仍收到原有的桥信封和业务参数。

Vitest 检查 Dimina 可读的标记和两种序列化路径。Chrome 验证真实 worker 中的握手和普通调用仍能到达 WASM 宿主。
