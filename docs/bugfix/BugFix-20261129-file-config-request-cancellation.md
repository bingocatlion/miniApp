# BF-20261129-01 · 原生文件配置请求取消

## 复现

回环服务收到含 Bearer 与 `X-App-Id` 的文件配置 GET 后保留响应。调用方释放 `refresh_fs_config` 的 future，连接仍然存活。RED 收到 `Err(Elapsed(()))`，原来的阻塞线程继续等待 HTTP 响应。

## 修复

原生 `SimpleHttpClient` 接入异步 `HttpClient`，克隆实例共享延迟初始化的 Reqwest 客户端。`FileClient::get_fs_config` 成为异步方法，`FileManager` 直接等待结果。取消请求会释放连接，刷新失败仍保留上一次成功的配置。凭据不随 HTTP 重定向重发，3xx 状态交给调用方。

## 验证

三个回环合同验证取消关闭连接、HTTP 与业务错误映射、坏响应保留原配置和 307 不转发。原生默认库通过 195 项，2 项既有测试需要真实 API。原生 `im,p2p` 与 WASM 文件 feature 编译通过。
