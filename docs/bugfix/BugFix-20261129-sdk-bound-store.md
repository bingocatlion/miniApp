# BF-20261129-81 · 绑定应用的持久 KV

## 复现

使用签名启动票据绑定的应用缺少 `AppSession::store()` 入口。独立的 `AppKv` 用例只能验证物理键的前缀。

## 修复

绑定应用在获得 `store` 能力后，可按规范命名空间读、写和删除 KV。原生在 SDK 工作线程执行 SQLite，浏览器使用应用专属 IndexedDB。首次打开重用当前绑定的存储句柄。解绑前已接收的操作结束后再清数据。已过期的持久化记录在读取时隐藏，避免跨宿主读取与清理覆盖同时更新的新值。

## 验证

签名 HTTP 和原生 SQLite 验证两个小程序及两个实例的同键隔离、票据能力拒绝、到期、删除、保留、清理和旧句柄失效。原生路径测试覆盖目录和文件符号链接，确认外部数据不变。Chrome 使用实际 IndexedDB 验证同键隔离及解绑后的两种模式，平台 HTTP 由浏览器夹具提供。 [原生合同](../../sdk/core/tests/platform_device_session.rs) [Chrome 合同](../../sdk/core/tests/wasm_app_store.rs)
