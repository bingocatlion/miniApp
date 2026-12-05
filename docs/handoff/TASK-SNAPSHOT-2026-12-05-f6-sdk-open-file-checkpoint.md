# F6 2.2 SDK Open 上传检查点

Rust SDK 提供 `OpenFileClient::upload_checkpointed` 和 `AppSession::upload_file_checkpointed`。宿主可保存检查点并在重开后使用同一份文件数据。检查点按签发方和源文件摘要校验，`AppSession` 同时绑定应用、设备与账号，并在每次请求使用当前 `file.write` 授权。 [SDK 文件设计与示例](../detailed-design/sdk/mp-sdk-core.md)

SQLite 回环合同模拟了三个中断。首次预签名响应丢失后，重放原请求取回会话引用和完成地址，再获取该会话的新链接。第一片被存储接收但响应丢失时从存储回执恢复，仅补传第二片。发布已发出但回执丢失时，重放原完成请求 ID 和按编号排列的 ETag。替换同样长度的源文件会被拒绝。

本机通过 26 项非 IM 文件测试和 38 项原生设备会话测试。无头 Chrome 使用真实 IndexedDB 重开检查点，验证存储确认的 ETag 能直接用于完成请求。浏览器用例通过 1 项，网络夹具模拟平台与对象存储。

F6 2.2 继续跟踪持久队列的任务入口、原始字节保存、重开调度及任务回收。当前 SDK 回调要求调用方保存有权访问的原始字节和检查点。 [OpenSpec 清单](../../openspec/changes/f6-sdk-core-and-bindings/tasks.md)
