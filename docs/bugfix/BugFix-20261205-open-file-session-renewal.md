# BF-20261205-OPEN-FILE-RENEWAL-01 Open 预签名续签创建了新会话

2026-12-05。在真实 PostgreSQL 和本地存储合同中，先用预签名 URL 上传分片，再向 `POST /v1/open/files:presign` 提交原 `upload_session_ref`。修复前的 HTTP 响应返回了另一条会话引用，原分片无法用于新的完成地址。

请求目录新增可选会话引用。续签在原会话行锁内核对当前应用和用户范围、文件声明及会话状态。服务以存储端列出的编号、大小和 ETag 为准，只为缺失或大小不符的分片签发链接。幂等回执与原会话读取使用同一事务，当前授权先于回放检查。

`open_file_presign_postgres_contract_test` 从会话引用不一致的断言开始，覆盖同一会话和完成地址、重复请求、两片上传中的尺寸不符、已完成和过期会话，以及撤回授权后的拒绝。 [服务端文件设计 §14.1](../detailed-design/services/mp-server.md)
