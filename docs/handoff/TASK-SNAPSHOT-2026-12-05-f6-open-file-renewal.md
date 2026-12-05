# F6 2.2 Open 文件会话续签

客户端可以向 `POST /v1/open/files:presign` 提交原文件声明和 `upload_session_ref`。服务沿用原上传会话、底层 multipart ID 与公开完成地址。`uploaded_parts` 返回已核验的分片编号与 ETag，`parts` 返回缺失或尺寸不符分片的签名 PUT 链接。新链接受会话截止时间限制。 [Open 文件 API](../detailed-design/services/mp-server.md)

首次预签名继续返回完整 PUT 计划。调用方用新的请求 ID 获取当前续签计划，重试同一次请求时沿用原 ID。授权撤回后，已保存的续签回执也无法读取。 [回归记录](../bugfix/BugFix-20261205-open-file-session-renewal.md)

本机 PostgreSQL、Open HTTP 和对象存储合同共通过 31 项。续签合同核对完整分片回执、两片上传中尺寸不符的分片重签、过期和已完成会话拒绝续签。原生非 IM SDK 回环通过 3 项，WASM `file` feature 编译通过。契约生成检查与 59 项生成器测试通过。

F6 2.2 仍需把 SDK 持久任务重开、分片回执及完成重放接到 Open HTTP 入口。核验项包括原生运行时与浏览器运行时重开后沿用原会话和文件引用。 [OpenSpec 清单](../../openspec/changes/f6-sdk-core-and-bindings/tasks.md)
