# BF-20261205-WEB-146 干净 Docker 的浏览器验收矩阵

此前独立 Compose 已覆盖私聊、设备管理和 Web Push。真实网页群聊和附件测试使用各自的本机服务夹具，缺少一个把这些场景全部接到干净 Docker 的公开入口。回归先确认原 npm 入口无法按要求报告冻结 SDK 缺失的群聊和附件导出。

新增 `test:acceptance:docker:matrix`，启动前汇报全部缺失导出，并核对要挂载的静态包与被检查的 SDK 的 WASM 摘要。现有浏览器群聊、附件流程可运行在同一套 Compose 夹具。PostgreSQL 账号与 MinIO 凭据保留在各自容器作用域。测试在项目内读取 SQL 和正式对象计数，并在退出后核对项目资源与临时账号目录。

受控测试验证缺失导出和静态 WASM 不一致时 Docker 未被调用，也验证满足条件时三组测试文件收到矩阵配置。Chromium 和 Playwright WebKit 用新夹具各启动一个干净项目，验证三账号登录、空群表和 MinIO 正式对象为空。WebKit 另验证私聊收件，两轮均回收资源与临时账号资料。真实冻结包仍缺九个导出，矩阵在创建 Compose 项目前结束。 [回执](../../openspec/changes/standalone-web-im/evidence/local-web-docker-browser-matrix.json)
