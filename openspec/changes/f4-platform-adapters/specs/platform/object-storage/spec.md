# Spec Delta

## Purpose

定义对象存储三种后端的选择与一致行为、按租户划分的对象键、分片上传会话的生命周期、CDN 签名 URL 与前缀签名，以及存储配额计量，使包、用户文件与导出文件共用同一套可替换的存储基础设施。

## ADDED Requirements

### Requirement: 存储后端选择
系统 SHALL 按 `STORAGE_BACKEND ∈ {local, proxy_s3, direct_s3}` 选择后端，`proxy_s3`、`direct_s3` 需要 feature `s3-storage`；值非法、所选后端未编译或初始化失败时 MUST 启动失败并在日志指明配置项；就绪检查以 `exists(bucket, ".probe")` 判定存储可用。

#### Scenario: 未编译的后端
- **WHEN** 以 `--no-default-features` 构建的二进制配置 `STORAGE_BACKEND=direct_s3`
- **THEN** 启动失败，错误信息含 `STORAGE_BACKEND` 与缺少的 feature 名 `s3-storage`

#### Scenario: 存储不可达
- **WHEN** 运行中对象存储不可达
- **THEN** `GET /api/v1/health/ready` 返回 503 且 `checks.storage` 为失败

### Requirement: 三后端行为一致
`local`、`proxy_s3`、`direct_s3` SHALL 对上传、流式上传、下载、范围下载、删除、存在性、大小、元数据、分片初始化 / 上传 / 完成 / 中止 / 列出分片、预签名上传 / 下载 / 分片 URL 给出相同的可观察结果与错误类别；同一组契约断言 MUST 在三种后端上全部通过。

#### Scenario: 删除不存在的对象
- **WHEN** 三种后端分别删除不存在的对象后调用 `exists`
- **THEN** 三者返回相同的结果类别，`exists` 均为 false

#### Scenario: 范围下载
- **WHEN** 上传 1 MiB 对象后下载字节范围 `[100, 199]`
- **THEN** 三种后端都返回同样的 100 字节

### Requirement: 对象键按租户划分
平台写入的对象键 SHALL 以租户 UUID 为第二段：包 `packages/{tenant_id}/{miniapp_id}/{version_id}.zip`，用户文件 `files/{tenant_id}/{miniapp_id}/{owner}/{file_id}`，导出 `tmp/{tenant_id}/…`；构造对象键的接口 MUST 要求显式租户参数，不接受调用方拼接的完整键。

#### Scenario: 包对象键
- **WHEN** 为租户 T、小程序 A、版本 V 生成包对象键
- **THEN** 键为 `packages/T/A/V.zip`

### Requirement: 分片上传会话创建
创建上传会话 SHALL 校验 `part_size` 在 5–64 MiB（默认 8 MiB）且总大小不超过所属用途的上限（包 100 MB 系统硬上限，超限 `FileTooLarge` 1601），写 `mp_file.upload_session(state=open, expires_at=now+24h)`，初始化底层分片上传，并为每个分片返回 1 小时有效的预签名 URL。

#### Scenario: 分片过小
- **WHEN** 以 `part_size = 4 MiB` 创建会话
- **THEN** 返回 `code=1001`，不写会话行

#### Scenario: 包超过 100 MB
- **WHEN** 以 `purpose=package`、`total_size = 101 MB` 创建会话
- **THEN** 返回 `code=1601`

#### Scenario: 正常创建
- **WHEN** 以 `total_size = 20 MiB`、默认分片创建会话
- **THEN** 返回 3 个分片 URL，会话 `state=open`、`expires_at` 为 24 小时后

### Requirement: 分片上传会话完成
完成会话 SHALL 要求会话为 `open` 且全部分片已上传、对象大小等于 `total_size`、提供了 `sha256` 时与对象内容一致；满足则置 `completed`（对已 completed 会话重复调用幂等返回首次结果），否则分片缺失或大小不符返回 `FileUploadIncomplete`（1603）且会话保持 `open`，sha256 不符返回 `InvalidParams`（1001）并删除已合并对象。

#### Scenario: 缺一个分片
- **WHEN** 3 个分片只上传了 2 个就调用完成
- **THEN** 返回 `code=1603`，会话仍为 `open`

#### Scenario: 重复完成
- **WHEN** 对已 `completed` 的会话再次调用完成
- **THEN** 返回与首次相同的结果，配额与文件行不重复累加

#### Scenario: 已过期会话
- **WHEN** 对 `expired` 或 `aborted` 的会话调用完成
- **THEN** 返回 `code=1001` 且 `details.reason="session_not_open"`

### Requirement: 上传会话中止与过期回收
客户端中止 SHALL 把会话置 `aborted` 并中止底层分片上传；`upload_session_reaper` worker MUST 把 `expires_at < now` 的 `open` 会话置 `expired` 并中止底层分片上传，每批 ≤ 1000。

#### Scenario: 过期回收
- **WHEN** 会话创建 24 小时零 1 分钟后 reaper 运行
- **THEN** 会话 `state=expired`，底层存储中该分片上传已不存在

### Requirement: CDN 签名 URL
配置 `MANIFEST_CDN_BASE` 时，系统 SHALL 生成 `{base}/{storage_key}?exp={unix}&sig={base64url(HMAC-SHA256(cdn_key, "/" + storage_key + "\n" + exp))}`，`exp` 向上取整到 60 秒边界；未配置时 MUST 回落为存储后端的预签名下载 URL，有效期相同。

#### Scenario: exp 取整
- **WHEN** 在 unix 时间 1000 秒签名、ttl 600 秒
- **THEN** `exp = 1620`（1600 向上取整到 60 的倍数）

#### Scenario: 同一分钟签名相同
- **WHEN** 同一对象在同一分钟内签名两次
- **THEN** 两个 URL 完全相同

#### Scenario: 未配置 CDN
- **WHEN** `MANIFEST_CDN_BASE` 未配置时签名 ttl 600 秒
- **THEN** 返回存储后端预签名 URL，600 秒后访问被拒

### Requirement: 前缀签名
前缀签名 SHALL 生成 `{base}/_s/{exp}/{sig}/{prefix}`，`sig = base64url(HMAC-SHA256(cdn_key, "/" + prefix + "\n" + exp))`；未配置 CDN 时前缀签名 MUST 返回"不支持"错误而不是退化为单对象签名。

#### Scenario: 校验前缀
- **WHEN** 用平台提供的校验函数校验 `{base}/_s/{exp}/{sig}/packages/T/A/V/web/` 之后拼接 `pages/index.js` 的路径
- **THEN** 在 `exp` 前校验通过；路径改为 `packages/T/A/OTHER/web/x.js` 时校验失败

### Requirement: CDN 签名密钥轮换
CDN 签名密钥 SHALL 由 `CDN_SIGN_KEY_REF` 经 KMS 解出，支持新旧两把并存。签名只用最新密钥。校验函数在轮换后 10 分钟内接受两把密钥中任一签名，并且每个链接仍须满足自己的 `exp`。轮换满 10 分钟时从验签集合移除旧密钥。

#### Scenario: 轮换窗口内旧 URL
- **WHEN** 轮换后 5 分钟校验轮换前签发且未过期的 URL
- **THEN** 校验通过；轮换 11 分钟后旧密钥签名的 URL 校验失败

#### Scenario: 前缀链接的到期时间晚于旧密钥退役
- **WHEN** 轮换满 10 分钟时校验一条仍未到 `exp` 的旧密钥 Web 前缀链接
- **THEN** 校验失败

### Requirement: 存储配额原子计量
小程序文件配额 SHALL 以 `UPDATE mp_file.file_quota_usage SET used_bytes = used_bytes + n, file_count = file_count + 1 WHERE … AND used_bytes + n <= quota` 原子累加，0 行更新时返回 `FileQuotaExceeded`（3700）并删除已上传对象；删除文件时同步扣减；并发累加 MUST 不超过配额。

#### Scenario: 并发上传逼近配额
- **WHEN** 配额剩余 10 MB 时 5 个 4 MB 文件并发完成
- **THEN** 恰好 2 个成功，3 个返回 `code=3700`，`used_bytes` 不超过配额

#### Scenario: 删除释放
- **WHEN** 删除一个 4 MB 文件
- **THEN** `used_bytes` 减少 4 MB、`file_count` 减 1
