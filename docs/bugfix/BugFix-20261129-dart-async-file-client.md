# BF-20261129-68 · Dart FileClient 直接传输异步完成

## 复现

直接上传、下载和取消接口在 Dart 一侧返回 Future，旧 C 入口仍在返回之前同步等待对应的 SDK 操作。原生库缺少可异步完成的文件入口。

## 修复

三个接口通过文件客户端执行器及完成回调。FFI 在提交时复制上传数据和字符串，Dart 复制并释放下载结果。原生任务持有文件客户端，Dart 在任务执行中释放句柄时，已受理的任务仍可完成。SDK 返回的网络和文件操作错误详情由回调转交给 Dart。

## 验证

真实 Dart 动态库连接同一 isolate 的回环服务器。用例涉及真实 SDK 登录、应用 ID 请求头、二进制 multipart 上传与下载、拒绝下载的 HTTP 403 详情、取消操作入口，以及释放文件和认证句柄后仍完成在途下载。Rust 179 项、Dart 25 项通过。 [回归用例](../../sdk/bindings-dart/test/file_native_client_async_test.dart)
