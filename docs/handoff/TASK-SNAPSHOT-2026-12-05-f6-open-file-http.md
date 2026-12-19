# F6 2.2 非 IM 文件上传接入

`OpenFileClient` 支持仅启用 `file` 的独立 SDK。启用 `file,updates` 的应用宿主可调用 `AppSession::upload_file`，由 SDK 在当前绑定内取得 `file.write` 凭据。两个入口采用生成的 presign 与 complete 请求类型，按 8 MiB 拆分内容。对象 PUT 省略平台凭据，完成调用使用同一平台 origin 和原始 ETag。 [SDK 调用示例](../detailed-design/sdk/mp-sdk-core.md#open-api-文件上传)

两条实现前回归分别触发上传传输和应用授权的显式未实现。实现后，本机 HTTP 夹具核对了文件内容、Bearer 接收方、UUID v7、分片顺序和完整 ETag 列表。测试也覆盖跨源完成地址、缺少 ETag 和保留服务端 3700 限额拒绝的请求 ID 及详情。

完成请求收到 1101 时，应用入口以新凭据重放该请求一次，沿用原请求 ID 和请求体，避免重传分片。 [回归记录](../bugfix/BugFix-20261205-open-file-token-replay.md)

仅启用 `file` 的三个 HTTP 测试通过，依赖树无 `mp-im-protocol`。`file,updates` 的 254 项测试通过，2 项沿用现有忽略标记；IM 文件回归 116 项通过，4 项沿用现有忽略标记。`file,updates` 的 `wasm32-unknown-unknown` 编译检查通过。

服务端 Open 面目前挂载授权收据接口。F6 2.2 继续跟踪文件路由与 PostgreSQL、对象存储的真实联调，以及非 IM 持久队列的接入。 [OpenSpec 清单](../../openspec/changes/f6-sdk-core-and-bindings/tasks.md)

发布数据需要同时覆盖小程序用户和机密客户端。现有 `public.files` 同时有 `owner_user_id uuid` 与必填的 `uploader_id bigint REFERENCES public.users(id)`，现有用户令牌读取器也会拒绝客户端令牌。挂载文件路由时需验证两类主体的授权范围和发布记录，并守住旧版文件读取接口的兼容性。 [服务端详细设计 §14.1](../detailed-design/services/mp-server.md)
