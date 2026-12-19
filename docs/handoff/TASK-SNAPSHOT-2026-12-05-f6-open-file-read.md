# F6 7.2 Open 文件读取

已发布的小程序文件可通过 Open API 读取元数据，并通过 302 取得短期签名下载地址。授权检查使用实时 `file.read`。用户令牌限当前应用及自身文件，机密客户端令牌限当前应用内的文件。元数据只返回文件引用、名称、大小、MIME 类型和创建时间。 [服务设计](../detailed-design/services/mp-server.md#141-文件-fileopenfilesdevfiles)

本地隔离 PostgreSQL 17 合同先复现下载 404。补齐路由后，通过受限服务角色上传并完成文件，再读取元数据及下载地址。用签名 GET 取回原始字节。跨租户、应用、账号、缺读权限、删除及授权撤销的请求均被拒绝。Open 文件、Store 与路由登记共六项回归通过。 [红灯与修复记录](../bugfix/BugFix-20261205-open-file-read.md) [实库合同](../../crates/mp-server/tests/open_file_presign_postgres_contract_test.rs)

API 契约包 292 项测试通过，生成物一致性检查通过。实际路由清单在 Open 面报告 `open.files.get` 和 `open.files.download`。

F6 仍为 57/73。7.2 下一阶段将 Open 文件元数据与下载接到应用会话，再迁移仍使用旧 `AuthManager` 的文件调用。 [OpenSpec 任务](../../openspec/changes/f6-sdk-core-and-bindings/tasks.md)
