# mp-miniapp 小程序注册、版本、包上传与校验

> 权威级别：服务端模块设计（第 4 级）。表 `db/schema.md` §6（`mp_miniapp`）；状态机 `db/state-machines.md` §1（版本 `uploaded → validating → dev|invalid`）、§3（`miniapp.state`）；接口 `api/catalog.md` §3 `dev.apps.*`、`dev.versions.*`；错误码 3000–3105、3700。架构依据 §G、§Z、§T；决策 D2（本地 `dmcc build`，服务端不跑 Node）。

## 1. 职责

小程序登记（`app_id` / 别名 / AppSecret）、多语言元数据、能力与 scope 申请、版本创建、包上传（流式写对象存储）、异步包校验与静态扫描、`scan_report`、能力声明检查。审核与发布分别在 `mp-review`、`mp-release`。

## 2. 模块树

```text
mp-miniapp/src/
  distribution.rs    发布快照、清单可见性、灰度选版、启动许可
  events.rs          SDK 事件校验
  launch_ticket.rs   启动票据格式、签发期限与摘要校验
  sdk_oauth/         应用授权、授权码兑换、令牌刷新与重放处置
  registry.rs        [新] MiniAppService：create/update/delete/suspend/unsuspend/secret_rotate/i18n_put/capabilities_request
  ids.rs             [新] app_id 生成、alias 校验
  version.rs         [新] VersionService：upload/list/get/download/withdraw（submit 由 mp-review 调用）
  upload.rs          [新] multipart 流式接收 → StorageBackend::upload_stream
  validate/
    mod.rs           [新] PackageValidator（§6）
    zip_safety.rs    [新] 路径与条目检查
    app_config.rs    [新] main/app-config.json 解析
    scan.rs          [新] 静态扫描规则引擎（§7）
  worker.rs          [新] package_validator worker（PG 租约，mp-server §8）
  repository/…       diesel_impl
```

存储复用 [搬: `crates/backend/src/storage/traits.rs` `StorageBackend`：`upload_stream`:39、`download_stream`:52、`get_metadata`:79、`generate_presigned_download_url`:150、`delete`:70]；`FileService` 的校验与配额思路 [参: `services/file.rs:513 validate_upload`]。

### 2.1 分发规则的独立接入

`mp-miniapp::distribution` 提供发布快照和分发规则。调用方从已授权的租户范围读取 `ReleaseSnapshot`，将快照、宿主 ID 和设备分桶摘要交给该库。`mp-dist` 提供分桶与发布槽位的基础类型和算法。

例如清单入口依次调用 `check_manifest_visibility(&snapshot, host_id)`、`select_manifest_slot(&snapshot, &device_hash)` 和 `compatible_manifest_slot(&snapshot, selected, reported.as_ref())`。启动入口用 `decide_launch` 传入实时租户状态，获得启动许可或业务拒绝。宿主根据结果映射 HTTP 错误或签发启动票据。 [独立调用示例](../../../crates/mp-miniapp/tests/launch_policy.rs)

当前 `mp-server` 的 PostgreSQL 宿主仍装配分发路由、鉴权、缓存和票据仓储。宿主继续使用已有 API 和发布快照 JSON。独立 `mp-im-gateway` 使用自己的接线。

SDK 事件入口用 `mp-miniapp::events::SdkEvent::parse` 校验应用 ID、事件类型、时间及版本号，并取得规范事件名。宿主校验签名、限制每个宿主密钥的速率并解析租户内应用。收件记录和分析 outbox 使用同一个事务。 [独立调用示例](../../../crates/mp-miniapp/tests/event_ingestion.rs)

宿主调用 `SdkEvent::dedup_key` 生成重试摘要。摘要绑定宿主与设备，优先使用非空 SDK 事件 ID。旧 SDK 缺省或传空 ID 时，使用原事件类型、应用 ID 和 UTC 毫秒时间。写入适配器把摘要编码成既有十六进制格式。

小程序启动通过授权后，由 `mp-miniapp::launch_ticket::LaunchTicket::issue(now)` 签发 24 小时票据。宿主将 `ticket.token.hash()`、`ticket.expires_at` 和设备绑定写入租户事务，响应中交付 `ticket.token.expose()`。读取时用 `LaunchTicket::presented_hash` 验证票据格式，然后按租户、设备、摘要和有效期查询。启动票据仓储随 `miniapp-distribution` 装配。 [独立调用示例](../../../crates/mp-miniapp/tests/launch_ticket_policy.rs)

默认平台构建开启 `miniapp-distribution`。仅需 PostgreSQL IM 宿主时，可用 `cargo build --locked -p mp-server --no-default-features --features diesel-backend,im --bin mp-server`。该组合保留设备注册与 IM 凭据入口，清单、轮换、启动检查与事件上报返回 404 / 1002。设备注册仍交付现有 DTO 中的首次清单令牌。 [IM 宿主构建合同](../../../scripts/test/im-host-dependency-boundary.sh)

### 2.2 SDK OAuth

启用 `mp-miniapp/sdk-oauth-postgres` 可使用 `sdk_oauth::postgres::issue_sdk_code` 签发授权码，并用 `sdk_oauth::token::{redeem_sdk_code, refresh_sdk_token}` 兑换和刷新。调用方打开真实的 Auth 租户事务，并用同一连接处理设备会话复核及 outbox 写入。

例如收到已验证设备的 code 兑换请求时，宿主先检查客户端配额，再在同一租户事务调用 `redeem_sdk_code`。库锁定当前授权码、验证 S256，并复核应用绑定和同意。随后写入令牌哈希并回调宿主的 `SdkTokenEffects::write_event`。回调失败会回滚令牌写入。授权码重放和刷新族重放均按现有策略处理。 [实库调用示例](../../../crates/mp-server/tests/sdk_authorize_postgres_contract_test.rs)

## 3. app_id 与别名

- `app_id = "mp_app_" + crockford_base32(miniapp.id)`（uuid v7 → 26 字符，总长 33）；与 `ids-time-config.md` §1 一致，小写输出，解析时大小写不敏感。
- `app_alias`：`^[a-z][a-z0-9_]{3,31}$`，租户内唯一；保留字（`admin`、`system`、`mp_*` 前缀、`test`）拒绝；设置后可改，但旧别名释放后 180 天内不能被任何小程序占用（`mp_miniapp.alias_history`，schema §6）。
- 解析函数 `resolve_app(conn, tenant_id, key: &str)`：`mp_app_` 前缀按 id 解码；否则按 `(tenant_id, app_alias)`；分发面路径 `{appId}` 两者均接受。

## 4. AppSecret

- `dev.apps.create` / `dev.apps.secret.rotate`：`secret = "mps_" + base64url(32 随机字节)`（`mps_` 前缀，`ids-time-config.md` §1），返回明文一次；存 `app_secret_hash = argon2id(m=19456KiB, t=2, p=1)`（与控制台口令同参数 [参: `services/auth.rs:765 hash_password`]），`secret_rotated_at=now`。
- 轮换无宽限期（code2session 是兼容路径，开发者服务器同步更新）；轮换审计 `app.secret_rotated`，邮件通知 Owner/Admin。
- 校验（`dist.auth.code2session`）：argon2 校验成本高，加 Redis 正缓存 `mp:appsecret:{app_id}:{sha256(secret)}` 5 分钟；轮换时删除前缀。

## 5. 小程序登记与元数据

`dev.apps.create{name, category, description, icon_file_id?, app_alias?, i18n?}`（Editor+，`require_org_role`）：

1. 组织 `active`；`QuotaGuard::check(MiniApps,+1)`；`(tenant_id, name)` 唯一 → `MiniAppNameTaken`（3002）。
2. `category` ∈ 平台类目表（`platform_settings.categories`）；`icon_file_id` 必须为本租户 `files`，PNG/JPEG，≤ 512KB，正方形 ≥ 144px（读取图片头校验）。
3. `i18n` 每个 locale ∈ 租户 `locales`，条目数 ≤ `max_locales`；写 `miniapp_i18n`。
4. 同事务：`miniapp(state=draft, listing=unlisted)`、两条 `oauth_client`（`production`、`sandbox`，`client_id = app_id` 与 `app_id + ".sandbox"`，`mp-auth` 负责后续配置）、审计、search outbox `upsert miniapps_{tenant}`（unlisted 文档只在控制台索引可见）。
5. 返回 `{app_id, app_secret}`。

`dev.apps.update`：`expected_revision`；改名同样检查唯一；变更名称 / 描述 / 图标 / 类目写 search outbox。

更新时，`platform_settings.categories` 是平台允许的类目编码数组。图标输入接受上传接口返回的公开 `file_id` 和已有记录使用的文件 UUID。应用以内部 UUID 保存，响应返回可供文件接口使用的公开 `file_id`。图标必须是当前租户已完成的未加密上传，通过实际图片头和尺寸校验后才能附加到应用。

`dev.apps.i18n.put{locale}`：upsert；`dev.apps.capabilities.request{capabilities[], scopes[], purpose}`：写入 `mp_miniapp.capability_request`（schema §6），同一小程序同时只允许一条 `pending`（再次申请合并到该行），由 `tenant.apps.capabilities.decide` 批准后合并入 `miniapp.capabilities` / `approved_scopes`；scope 必须在 `scope_catalog` 且 `min_auth_tier ≤ 套餐 auth_tier`，否则 `OAuthInvalidScope`（3412）。
`tenant.apps.list/get/suspend/unsuspend`、`admin.apps.list/get/suspend`（属主本模块）：见 state-machines §3；suspend 同事务写 `mp_auth.revocation_job(reason='miniapp_suspended', scope={miniapp_id})`（撤销链 R3，`mp-auth.md` §10）与审计 `miniapp.suspend{reason}`，提交后发布快照失效；`tenant.apps.capabilities.decide{capabilities[], scopes[], decision}` 把 `pending` 申请置 `approved|rejected`，approve 时并入 `miniapp.capabilities` / `approved_scopes` 并失效发布快照。
`DELETE`（Owner）：守卫无活动 release 或 `listing ∈ {delisted,…_offline}`；`tombstoned`；30 天后 `ttl_cleaner` 删包与文件并 `QuotaGuard::release(StorageBytes)`。

## 6. 版本上传

`POST /api/v1/dev/apps/{app}/versions`（multipart：`package`、`version_name`、`release_notes`、`declared_capabilities[]`、`declared_scopes[]`、`request_id`）：

1. 预检（读取 part 前）：`require_app_role(Editor)`；`miniapp.state ∈ {draft, active}`；`version_name` 符合 semver 且 `(miniapp_id, version_name)` 不存在；`Content-Length`（若有）≤ `max_total_pkg_mb`，否则 `PackageTooLarge`（3101）；单请求上传上限 `PACKAGE_SINGLE_REQUEST_MAX_MB=20`（catalog `dev.versions.upload`），超过 → `FileTooLarge`（1601，`details.use_upload_session=true`），更大的包必须走 §6.1；系统硬上限 `PACKAGE_HARD_LIMIT_MB=100` 对两条路径都生效 → `FileTooLarge`（1601）。
2. 生成 `version_id`；对象键 `packages/{tenant_id}/{app_id}/{version_id}.zip`（架构 §F）。
3. 流式：`package` part 经 `SizeLimitedStream`（计数超过 `max_total_pkg_mb` 立即中止）+ 增量 sha256 → `StorageBackend::upload_stream`。S3 后端按 8 MiB 分片 multipart。part 顺序要求 `package` 在最后（文本字段先到）；否则先缓冲文本字段（≤ 64 KiB）。
4. 中断处理：客户端断开 / 超时（`UPLOAD_IDLE_TIMEOUT_SECS=60`）/ 超限 → 调 `abort_multipart` 或 `delete` 清理对象；不写任何行；返回 `FileUploadIncomplete`（1603）或 `PackageTooLarge`。孤儿对象由 `upload_session_reaper` 按前缀扫描兜底（对象存在但无 `package_artifact` 且超过 1h → 删除）。
5. 事务（`TenantTx::run`）：`package_artifact(storage_key, sha256, size_bytes, main_size_bytes=0, file_count=0, app_config='{}', pages='{}', uploaded_by)`（占位，校验后回填）、`miniapp_version(state=validating, declared_*)`、`QuotaGuard::reserve(StorageBytes, size)`、审计 `version.upload`。状态机中 `uploaded` 是瞬态：本实现在同事务内直接写 `validating`（state-machines §1 表述为 `uploaded → validating`）。
6. 返回 `{version_ref, state:'validating'}`；`package_validator` worker 拾取 `state='validating'` 行（`FOR UPDATE SKIP LOCKED`，按 `created_at`）。

### 6.1 分片上传会话（包 > 20 MB 或弱网）

catalog `dev.versions.upload_sessions.create/complete/abort`，复用 `mp_file.upload_session` 与 [搬: `services/file.rs:1491 init_presigned_multipart`、`:1811 confirm_multipart`、`:1268 abort_multipart`]：

1. `create{version_name, size, sha256, release_notes?, declared_*}`：同 §6 第 1 步的预检（`size` 对套餐 `max_total_pkg_mb`）；`StorageBackend::init_multipart(bucket, key)`；`part_size = 8 MiB`；`upload_session(miniapp_id, user_id=NULL, file_id=NULL, storage_upload_id, part_size, total_size=size, sha256, expires_at=now+24h)`；`purpose='package'`，版本元数据（`version_name`、`release_notes`、`declared_*`、`uploaded_by`、`storage_key`）存 `upload_session.meta`（schema §11）；返回 `{upload_ref, part_size, parts[{n, url = generate_presigned_part_url(…, 1h)}]}`。`(miniapp_id, version_name)` 在会话期间以 Redis `SET NX mp:verup:{miniapp}:{version_name}` 占位，防止并发同名。
2. 客户端直传各分片到对象存储（不经 mp-server）。
3. `complete{etags[]}`：完成服务核对分片、合并对象并验证 `total_size`。存在预期 SHA-256 时，以流式读取校验合并结果。校验通过后，在会话事务中执行 §6 第 5、6 步（建 `package_artifact`、`miniapp_version(validating)`、`reserve(StorageBytes)`），写入首次响应并将会话置为 `completed`。后续包校验 worker 复核 SHA-256。分片不齐或大小不符返回 1603。SHA-256 不符时删除合并对象并返回 1001。
4. `abort`：`abort_multipart`，`state=aborted`。`upload_session_reaper` worker：`open AND expires_at < now` → `abort_multipart` + `expired`（state-machines §9）。

## 7. 包校验算法（`PackageValidator::validate`）

输入：zip 对象（`download_stream` 到本地临时文件，`tempfile` 于 `VALIDATE_TMP_DIR`，结束删除），`miniapp`，`plan`。输出：`ValidationOutcome{violations[], findings[], parsed}`。任一 violation → `invalid`。

1. **完整性**：重新计算 sha256 与库内一致，否则 `integrity_mismatch`。
2. **zip 结构**（`zip` crate，只读中央目录）：
   a. 条目数 ≤ `PACKAGE_MAX_FILES=5000`，否则 `too_many_files`。
   b. 每个条目名：UTF-8；不以 `/` 开头；不含 `\`、NUL；按 `/` 切分后无 `..`、`.` 段；长度 ≤ 255；否则 `unsafe_path{name}`。
   c. 外部属性中的 Unix 模式为符号链接（`S_IFLNK`）或设备文件 → `symlink_forbidden{name}`。
   d. 加密条目 → `encrypted_entry`。
   e. 解压炸弹：`Σ uncompressed_size ≤ max_total_pkg_mb × 4`，且单条目压缩比 ≤ 100，否则 `zip_bomb`。解压时用 `take(declared_size + 1)` 防止声明值造假。
   f. 重名条目（大小写折叠后）→ `duplicate_entry`。
3. **必需文件**：`main/app-config.json`、`main/logic.js` 存在且非空，否则 `missing{files[]}`（catalog 示例：`details.missing`）。
4. **大小**：`main/` 前缀未压缩总和 = `main_size_bytes` ≤ `max_main_pkg_mb`；每个分包 `sub_<root>/` ≤ `max_main_pkg_mb`；zip 总大小 ≤ `max_total_pkg_mb`；否则 `PackageTooLarge` 语义的 violation `size_exceeded{part,limit,actual}`。
5. **解析 `main/app-config.json`**（≤ 1 MiB，serde_json，拒绝重复 key）：
   - `app.pages: [string]` 非空，每项匹配 `^[A-Za-z0-9_\-/]+$`，对应 `main/` 下编译产物存在（dimina 产物命名 `pages_index_index.js` 形式：`page.replace('/', '_') + ".js"`）。
   - `app.subPackages|subpackages: [{root, pages[]}]`：`root` 唯一、不嵌套；页面不与主包重复；对应 `sub_<root>/logic.js` 存在。
   - `app.tabBar.list[].pagePath` ∈ pages；`list` 长度 2–5；图标路径在包内。
   - `app.entryPagePath`（若有）∈ pages。
   - 解析结果写入 `parsed{pages, subpackages, tab_bar}`。
6. **appId 匹配**：`app-config.json` 的 `projectConfig.appid`（或包根 `project.config.json.appid` / `config.json.appId`，按此优先级取第一个存在的）必须等于 `miniapp.app_id` 或 `app_alias`，否则 `PackageAppIdMismatch`（3102）；三者都不存在 → `missing{files:["appid"]}`。
7. **版本元数据**：`app.ext.minDiminaVersion`（若有）为合法 semver → 写 `miniapp.min_dimina_version`（取最大值）；`compiler_version`、`jssdk_version` 从 `main/app-config.json.compileInfo` 读取（缺失允许）。
8. **静态扫描**（§8）：生成 findings；`severity=fail` 的 finding 视为 violation，最终错误码 `PackageScanFailed`（3105）。
9. **能力 / scope 声明检查**：
   - `declared_capabilities ⊆ 能力枚举`（`file, media, store, request, update, im, p2p, animation`；v1 不提供 `navigate`、`location`、`payment` 能力）；`declared_scopes ⊆ scope_catalog`。
   - 代码中探测到的 ext 模块调用（`wx.extBridge({module:"MPFile"…})` 或 `@mp/miniapp-sdk` 的 `mp.file.*`）映射到能力，若能力未在 `declared_capabilities` 中 → finding `capability_undeclared{capability}`（warn；审核员可见，发布门禁 `capabilities_approved` 才是硬约束）。
   - `declared_capabilities ⊄ 套餐允许`（如 `im` 而 `im_tier=none`）→ violation `CapabilityNotDeclared` 语义的 `capability_not_in_plan`。
10. **结果写回**（`TenantTx::run`，worker 持租约栅栏）：
    - 成功：`package_artifact` 回填 `main_size_bytes, file_count, app_config, pages, subpackages, compiler_version, jssdk_version`；`scan_report(result=pass|warn)`；`version.state=dev`；`miniapp.state: draft → active`（首个 dev 版本）；把包解压到对象前缀 `{storage_key 去掉 .zip}/web/`（供 Web 宿主 `webBaseUrl`，R30，`mp-dist.md` §6；解压在写回事务之前完成，失败按第 11 步重试）；notify `version.validated` 给上传者。
    - 失败：`scan_report(result=fail, findings)`；`version.state=invalid`，`details.violations` 存入 `scan_report.findings`（`rule` 字段即 violation 码）；notify `version.invalid`；对象保留 7 天供下载排查，之后删除并 `release(StorageBytes)`。
11. worker 超时：单包校验上限 `VALIDATE_TIMEOUT_SECS=120`；超时或 panic → 重试 3 次（`miniapp_version` 无 attempts 列，用 Redis 计数 `mp:validate:attempts:{version_id}`；Redis 不可用时按 `updated_at` 判断：校验中超过 10 分钟视为失败一次），仍失败 → `invalid{rule:"validator_error"}`。

## 8. 静态扫描规则（`scan.rs`，scanner_version `1`）

扫描对象：包内全部 `.js` 文件（压缩后 JS，逐文件 ≤ 5 MiB，超过则只扫前 5 MiB 并加 finding `scan_truncated`）。实现：正则 + 轻量词法（跳过字符串与注释区分由 `oxc_parser` 解析 AST，解析失败回退正则）。规则表存于 `mp_miniapp.scan_rule`（schema §6，`severity ∈ {fail, warn}`，运营可调）；本表是扫描规则的唯一定义，`security/threat-model.md` §5 引用本表。默认：

| rule | 检测 | severity |
|---|---|---|
| `eval_call` | `eval(` 调用（AST `CallExpression callee=eval`） | fail |
| `new_function` | `new Function(` / `Function(` 构造 | fail |
| `remote_script` | `importScripts(`、动态 `import(` 参数非字面量、`document.createElement('script')`、`document.write(`、`require(` 参数为 http(s) URL | fail |
| `string_timer` | `setTimeout/setInterval` 第一参数为字符串 | warn |
| `forbidden_api` | `wx.navigateToMiniProgram`（v1 不支持跨小程序跳转）、`wx.requestPayment`（v1 不支持支付）→ fail；`__dimina_internal__.*`、`wx.extBridge` 中 `module` 不在 `MP*` 白名单 → warn | fail / warn |
| `external_domain` | 抽取所有字面量 URL（`https?://`、`wss?://`）的 host；与 `oauth_client(production).allowed_domains.{request,upload,download,socket}` 求差；差集非空 → finding（`detail.domains[]`） | warn（运行期 `mp.request` 才是强制，`OAuthDomainNotAllowed`） |
| `ip_literal_url` | URL host 为 IP 字面量 | warn |
| `obfuscation_hint` | 单行 > 50k 字符且熵 > 5.5 bit/char | warn |
| `secret_leak` | 匹配 `mps_[A-Za-z0-9_-]{40,}`、`mpat_`/`mprt_`/`hk_` 前缀串、`-----BEGIN (RSA )?PRIVATE KEY-----`、AWS key 模式（`AKIA[0-9A-Z]{16}`） | fail |
| `oversize_asset` | 包内单文件未压缩 > 2 MiB | warn |

每个 finding：`{rule, severity, file, line, detail}`；`scan_report.result = fail` 若有 fail，否则 `warn` 若有 warn，否则 `pass`。§7 第 2–6 步的结构类 violation（`unsafe_path`、`symlink_forbidden`、`zip_bomb`、`too_many_files`、`missing`、`size_exceeded`、`integrity_mismatch`）同样以 `severity=fail` 写入 findings。

## 9. 版本读取与下载

- `dev.versions.get`：含 `scan_report`、`package{pages, subpackages, main_size_bytes, size_bytes, file_count}`。
- `dev.versions.download`：302 到 `generate_presigned_download_url(bucket, key, 600s)`；审计 `version.download`。
- `dev.versions.withdraw`：委托 `mp-review::withdraw`（state-machines §1）。

## 10. outbox 与通知

| 通道 | 事件 |
|---|---|
| notify | `version.validated`、`version.invalid`（上传者 + 组织 Admin）、`app.secret_rotated` |
| search | `miniapps_{tenant}` upsert（create/update/i18n/suspend）、`versions_{tenant}` upsert（version 状态变化） |
| analytics | `VersionUploaded{tenant_id, app_id, size}`、`VersionValidated{result}` |
| webhook | 无（版本未审核前不通知开发者服务器） |

## 11. 配置

`PACKAGE_SINGLE_REQUEST_MAX_MB`（20）、`PACKAGE_HARD_LIMIT_MB`（100）、`PACKAGE_MAX_FILES`（5000）、`UPLOAD_IDLE_TIMEOUT_SECS`（60）、`VALIDATE_TIMEOUT_SECS`（120）、`VALIDATE_TMP_DIR`（`/tmp/mp-validate`）、`PACKAGE_BUCKET`（`mp-packages`）、`INVALID_PACKAGE_RETENTION_DAYS`（7）。

## 12. 指标

`mp_package_upload_bytes_total`、`mp_package_upload_aborted_total{reason}`、`mp_package_validation_duration_seconds{result}`（直方图，`ops/observability.md` §3）、`mp_package_scan_findings_total{rule,severity}`、`mp_package_validator_backlog`。

## 13. 测试点

| 层 | 用例（fixture 目录 `tests/fixtures/packages/`） |
|---|---|
| L0 | zip_safety：`../evil.js`、`/abs.js`、`a\\b.js`、symlink 条目、加密条目、10GB 声明炸弹、大小写重名 → 各自 rule |
| L0 | app_config：缺 pages、tabBar 指向不存在页、分包嵌套、appId 不符（3102）、别名匹配通过 |
| L0 | scan：`eval`、`new Function`、`setTimeout("…")`、字符串中的 "eval(" 不误报、外部域名差集、私钥泄露 |
| L1 | 上传中断（客户端断开）后对象被删除、无行残留；超过套餐大小在流中途中止 |
| L2 | 上传 → worker 校验 → `dev`；首个 dev 版本使 miniapp `draft → active`；invalid 版本 7 天后对象删除且配额释放 |
| L2 | 两个 worker 实例只有一个持租约；校验中 kill worker，租约过期后另一实例接续 |

## 14. 核心结构体

```rust
pub struct MiniApp { pub id: Uuid, pub tenant_id: Uuid, pub org_id: Uuid, pub app_id: String, pub app_alias: Option<String>,
    pub name: String, pub state: MiniAppState, pub listing: Listing, pub listing_reason: Option<String>,
    pub capabilities: Vec<Capability>, pub requested_scopes: Vec<String>, pub approved_scopes: Vec<String>,
    pub min_dimina_version: Option<semver::Version>, pub revision: i64 }
pub struct ValidationOutcome { pub violations: Vec<Finding>, pub findings: Vec<Finding>, pub parsed: Option<ParsedPackage> }
pub struct ParsedPackage { pub pages: Vec<String>, pub subpackages: Vec<SubPackage>, pub tab_bar: Option<TabBar>,
    pub main_size_bytes: u64, pub file_count: u32, pub app_config: serde_json::Value,
    pub min_dimina: Option<semver::Version>, pub compiler_version: Option<String>, pub jssdk_version: Option<String> }
pub struct Finding { pub rule: &'static str, pub severity: Severity, pub file: Option<String>, pub line: Option<u32>, pub detail: serde_json::Value }
#[async_trait] pub trait PackageValidator: Send + Sync {
    async fn validate(&self, zip_path: &Path, app: &MiniApp, limits: &PlanLimits, allowed: &AllowedDomains) -> ValidationOutcome;
}
```

## 15. 失败与降级

- 对象存储不可用：上传返回 `ServiceUnavailable`（1003，可重试，同 `request_id` 重放安全）；worker 退避重试，不把版本判 `invalid`。
- 校验器版本升级：`scan_report.scanner_version` 记录；已 `dev` 的版本不重扫；运营可通过 `admin.system.settings` 触发对 `*_review` 中版本的重扫（结果追加 finding，不改状态）。
