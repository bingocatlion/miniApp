# BF-20261128-44 Dimina Web 中公共 SDK 握手找不到 appId

Chrome 的 Dimina worker 中，手工附带 appId 的桥调用通过。载入真实公共 SDK 后，`mp.ready()` 得到 `available=false`，因为 Web 的 `wx.getAccountInfoSync()` 未提供同步账号 appId。

Web 宿主用已核验启动回执的 appId 设置 `__mpa`，与 `__mpt` 一起交给 `openApp`，覆盖调用方传入的同名字段。JS 壳优先读取该保留字段，并保留其他端的同步账号来源。宿主继续把真实容器 appId 传给 Rust 检查，票据仍决定应用授权。

Chrome worker 验证 `mp.ready()` 返回可用的 Web 环境，并且 `mp.auth.login()` 到达现有宿主占位处理器。用例同时保留跨应用及票据不符的拒绝断言。
