# BF-20261129-03 · 原生文件 HTTP 异步迁移

## 复现

- 回环服务发送整文件下载头后暂停正文。释放旧下载的等待方后，服务端仍然占用连接，等待断开返回 `Err(Elapsed(()))`。
- 接通异步 HTTP 后，释放 `EnhancedFileClient` 下载 future 曾在 `active_operations_count` 留下 1 条活动记录。

## 修复

原生文件详情、整文件下载、表单上传、预签名及分片上传沿用 `HttpClient` 的 Reqwest 连接池。`FileManager` 直接等待上传请求，已经登记的 ETag 随原会话保留。`EnhancedFileClient` 的活动记录随 future 结束或释放而清理。原生 `SimpleHttpClient` 的同步路径和 SDK 的 `ureq` 依赖已移除。

## 验证

回环服务确认取消整文件下载后 TCP 断开，进度包装器的活动记录清空。代理分片上传在第 2 段的响应未返回时取消，随后仅重传第 2 段，完成请求带两个已确认的 ETag。预签名分片使用独立对象存储 origin，收到原样签名查询和文件字节，应用头仅出现在平台 API，请求用对象存储返回的真实 ETag 完成。

`cargo tree --locked -p mp-sdk-core` 的默认和 `im,p2p` 组合均无 `ureq`。`mp-server` 的 Tempo 验收仍有独立的开发依赖。

默认 SDK 通过 345 项，`im,p2p` 库和集成套件通过 1,460 项。两次运行分别有 51 项和 68 项既有忽略。原生 FFI 与 WASM 文件组合编译通过。
