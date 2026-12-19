# Open 文件元数据与签名下载

应用在 Open API 上传并确认成功后，使用同一签发租户的 `file.read` 用户令牌请求 `GET /v1/open/files/{file}:download`。隔离 PostgreSQL 合同首次执行返回 404，符合旧服务只挂载上传方法的行为。

服务挂载元数据和签名下载路由。授权查询复用文件 OAuth 主体校验，通过租户、应用及用户约束查找已完成且未删除的文件。签发下载前重新核对对象键属于本次解析的租户、应用及文件标识。下载返回原生 302，路由的 Catalog ID 仍可用于挂载查询。新增迁移登记 `file.read`，已有配置的 scope 记录继续生效。

文件内容由既有对象存储的有期限 GET 签名提供。开放面元数据只返回应用可用的文件字段。 [服务设计](../detailed-design/services/mp-server.md#141-文件-fileopenfilesdevfiles)
